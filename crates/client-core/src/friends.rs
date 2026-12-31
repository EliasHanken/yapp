//! Friends from the client (`friends.v1`, docs/plans/2026-12-20-friends.md): your
//! friends, the requests waiting on you and the ones you sent, and who can send you
//! requests.
//!
//! The lists are held here as the server last said them: kept in the cache, so they
//! show at once on launch (even offline), fetched on connecting and again whenever the
//! server says they changed (`friends.changed`, from any of your devices or the other
//! person), each change told as [`ClientEvent::FriendsChanged`]. A server without
//! friends holds none, and nothing is asked of it.
//!
//! A request you sent shows only that it was sent: the server never says whether it was
//! seen, declined or held back, and a refused name gets one answer whatever the cause
//! ([`REFUSED`]). The name you typed is yours: it's never logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use yapp_domain::{FriendRequestId, FriendRequestsFrom, Known, UserId};
use yapp_protocol::friends::{
    FriendRequestOutcome, FriendSettingsDto, FriendsResponse, IncomingFriendRequestDto,
    SendFriendRequest, SendFriendRequestResponse, UpdateFriendSettingsRequest,
};
use yapp_protocol::reports::{ReportReason, ReportRequest, ReportedFriendRequest};

use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, Result};
use crate::fetching::fetch_until_held;

/// What every refused request says, whatever the reason (no such name, a bot, a deleted
/// account, or they don't take requests from you): the app can't tell them apart, and
/// mustn't seem to.
pub const REFUSED: &str =
    "No request went to that username. Check the spelling; they may not take friend requests.";

/// What answering or reporting a request that's no longer waiting says (cancelled, answered on
/// another device, or expired meanwhile). The lists are read again first, so it's
/// gone from them too.
pub const REQUEST_GONE: &str = "That request is gone.";

/// Where you stand with someone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FriendState {
    /// None of the below.
    None,
    /// You're friends.
    Friends,
    /// They asked you; it waits on you.
    AsksYou,
    /// You asked them (shown only when the server could say who you asked); cancel it
    /// with this id.
    Asked(FriendRequestId),
}

/// Your lists as last heard; empty until the server or the cache says.
pub(crate) struct Friends {
    lists: Mutex<FriendsResponse>,
    /// They were read since the server last connected: changes made while away are in them.
    current: AtomicBool,
    /// One read of the lists at a time, so an older answer never replaces a newer one.
    reading: tokio::sync::Mutex<()>,
    /// The refetch `friends.changed` asks for: at most one running and one more after
    /// it, however many frames come.
    refetch: Mutex<Refetch>,
    /// Reads of the lists from the server, for tests to count.
    #[cfg(test)]
    fetches: std::sync::atomic::AtomicUsize,
}

/// Where the refetch for `friends.changed` stands.
#[derive(Default)]
struct Refetch {
    running: bool,
    /// Another change came while it ran: read once more after it.
    again: bool,
}

fn empty() -> FriendsResponse {
    FriendsResponse {
        friends: Vec::new(),
        incoming: Vec::new(),
        outgoing: Vec::new(),
    }
}

impl Default for Friends {
    fn default() -> Self {
        Friends::holding(empty())
    }
}

impl Friends {
    fn holding(lists: FriendsResponse) -> Self {
        Friends {
            lists: Mutex::new(lists),
            current: AtomicBool::new(false),
            reading: Default::default(),
            refetch: Default::default(),
            #[cfg(test)]
            fetches: Default::default(),
        }
    }

    /// The lists `cache` kept from last time, or none.
    pub(crate) fn restored(cache: &Cache) -> Self {
        let lists = cache.friends().unwrap_or_else(|e| {
            tracing::debug!(error = %e, "reading cached friends failed");
            None
        });
        Friends::holding(lists.unwrap_or_else(empty))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FriendsResponse> {
        self.lists.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The requests waiting on you.
    pub(crate) fn incoming(&self) -> Vec<IncomingFriendRequestDto> {
        self.lock().incoming.clone()
    }

    fn refetch(&self) -> std::sync::MutexGuard<'_, Refetch> {
        self.refetch.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Shared {
    /// Read your lists from the server, keep them, and say if they changed.
    pub(crate) async fn refresh_friends(&self) -> Result<()> {
        let _turn = self.friends.reading.lock().await;
        #[cfg(test)]
        self.friends.fetches.fetch_add(1, Ordering::Relaxed);
        let lists: FriendsResponse = self.api.get_json("/v1/friends").await?;
        self.hold_friends(Some(lists)).await
    }

    /// The server has no friends: hold none, here or in the cache.
    pub(crate) async fn forget_friends(&self) -> Result<()> {
        let _turn = self.friends.reading.lock().await;
        self.hold_friends(None).await
    }

    /// Keep `lists` (none: a server without friends) if they differ from those held:
    /// the cache first, so it's never behind what was told, then here, then the event.
    /// A cache that can't be written still gets the event (the error is returned after),
    /// since the lists shown changed. The caller holds `reading`.
    async fn hold_friends(&self, lists: Option<FriendsResponse>) -> Result<()> {
        let shown = lists.clone().unwrap_or_else(empty);
        let changed = *self.friends.lock() != shown;
        if !changed && lists.is_some() {
            self.friends.current.store(true, Ordering::Relaxed);
            return Ok(());
        }
        let stored = self.cache.store_friends(lists.as_ref()).await;
        if changed {
            *self.friends.lock() = shown;
            let _ = self.events.send(ClientEvent::FriendsChanged);
        }
        self.friends.current.store(true, Ordering::Relaxed);
        stored
    }

    /// Whether you're friends with `user`; `None` while the list isn't read from the server
    /// since it connected, and the one kept from before doesn't have them.
    pub(crate) fn knows_friend(&self, user: UserId) -> Option<bool> {
        // Asked first: lists read in between are the newer ones.
        let current = self.friends.current.load(Ordering::Relaxed);
        let friend = self.is_friend(user);
        (friend || current).then_some(friend)
    }

    /// Whether you're friends with `user`, from the list held.
    pub(crate) fn is_friend(&self, user: UserId) -> bool {
        let lists = self.friends.lock();
        lists.friends.iter().any(|f| f.user.id == user)
    }

    /// After a change of yours succeeded, read the lists so they're current when it
    /// returns. A failed read doesn't undo the change: it's logged, and the server's
    /// `friends.changed` brings the lists soon anyway.
    async fn friends_after_change(&self) {
        if let Err(e) = self.refresh_friends().await {
            tracing::debug!(error = %e, "reading friends after a change failed");
        }
    }
}

/// After `ready`: note whether the server has friends (`has`), and fetch the lists in
/// the background (changes made while away weren't heard), or forget them.
pub(crate) fn connected(sh: &Arc<Shared>, has: bool) {
    sh.server_friends.store(has, Ordering::Relaxed);
    sh.friends.current.store(false, Ordering::Relaxed);
    fetch_until_held(sh, "friends", move |sh| async move {
        match has {
            true => sh.refresh_friends().await,
            false => sh.forget_friends().await,
        }
    });
}

/// The server said your lists changed: read them again in the background. A burst of
/// changes reads them at most twice: one read running, and one after it for whatever
/// came meanwhile.
pub(crate) fn changed(sh: &Arc<Shared>) {
    {
        let mut refetch = sh.friends.refetch();
        if refetch.running {
            refetch.again = true;
            return;
        }
        refetch.running = true;
    }
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        loop {
            if let Err(e) = sh.refresh_friends().await {
                tracing::debug!(error = %e, "fetching friends after a change failed");
            }
            let mut refetch = sh.friends.refetch();
            if !std::mem::take(&mut refetch.again) {
                refetch.running = false;
                return;
            }
        }
    });
}

/// `username` as typed, ready to send: without the spaces around it, then without one
/// `@` before it (copied from a mention); nothing else changes. Refused if nothing is
/// left.
fn typed(username: &str) -> Result<String> {
    let name = username.trim();
    let name = name.strip_prefix('@').unwrap_or(name);
    if name.is_empty() {
        return Err(ClientError::Refused("Type their username.".into()));
    }
    Ok(name.to_owned())
}

/// Why a send was refused. Only `you_blocked_them` says it was your block; any other
/// `403` reads as every refused name does ([`REFUSED`]), so nothing else can seem to
/// tell a cause.
fn send_refusal(e: crate::api::ApiError) -> ClientError {
    match ClientError::from(e) {
        ClientError::Forbidden => ClientError::Refused(REFUSED.into()),
        other => other,
    }
}

impl ClientHandle {
    /// Whether the server has friends (`friends.v1`), as of the last connection: offer
    /// them only then; false until connected once. The lists may still show from the
    /// cache before that.
    pub fn server_has_friends(&self) -> bool {
        self.shared.server_friends.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server has friends and message
    /// requests, as `ready` would, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has(&self, friends: bool, dm_requests: bool) {
        self.shared.server_friends.store(friends, Ordering::Relaxed);
        self.shared
            .server_dm_requests
            .store(dm_requests, Ordering::Relaxed);
    }

    /// Pretend these are your friends and the requests waiting, for an app's tests with an
    /// offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_friends(&self, lists: FriendsResponse) {
        *self.shared.friends.lock() = lists;
    }

    /// Asked of a server without them (or before connecting), nothing is sent.
    fn need_friends(&self) -> Result<()> {
        match self.server_has_friends() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// Your friends (by username), the requests waiting on you and the ones you sent
    /// (newest first), as last heard; no requests from someone you blocked.
    pub fn friend_lists(&self) -> FriendsResponse {
        let mut lists = self.shared.friends.lock().clone();
        let blocked = self.shared.blocks.all();
        lists.incoming.retain(|r| !blocked.contains(&r.user.id));
        lists
    }

    /// Where you stand with `user`, from the lists held.
    pub fn friend_state(&self, user: UserId) -> FriendState {
        if self.shared.is_friend(user) {
            return FriendState::Friends;
        }
        let lists = self.shared.friends.lock();
        if lists.incoming.iter().any(|r| r.user.id == user) {
            FriendState::AsksYou
        } else if let Some(r) = lists.outgoing.iter().find(|r| r.user_id == Some(user)) {
            FriendState::Asked(r.id)
        } else {
            FriendState::None
        }
    }

    /// Ask someone to be your friend by their exact username (case doesn't matter).
    /// `Friends` if they had asked you (this accepts theirs), otherwise `Sent`, which
    /// is all you learn: whether it reaches them is theirs. A name that gets no request
    /// is refused with [`REFUSED`], whatever the reason.
    pub async fn send_friend_request(&self, username: &str) -> Result<FriendRequestOutcome> {
        let body = SendFriendRequest {
            username: Some(typed(username)?),
            user_id: None,
        };
        self.send_request(&body).await
    }

    /// [`send_friend_request`](Self::send_friend_request) to someone you can already
    /// see (you share a workspace or a conversation), by id.
    pub async fn send_friend_request_to(&self, user: UserId) -> Result<FriendRequestOutcome> {
        let body = SendFriendRequest {
            username: None,
            user_id: Some(user),
        };
        self.send_request(&body).await
    }

    async fn send_request(&self, body: &SendFriendRequest) -> Result<FriendRequestOutcome> {
        self.need_friends()?;
        let sent = self
            .shared
            .api
            .send_json(reqwest::Method::POST, "/v1/friends/requests", body)
            .await
            .map_err(send_refusal)?;
        let r: SendFriendRequestResponse = sent
            .json()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;
        self.shared.friends_after_change().await;
        Ok(r.outcome)
    }

    /// Accept `from`'s request: you're friends when this returns. One that's no longer waiting
    /// is refused with [`REQUEST_GONE`], once the lists have been read again.
    pub async fn accept_friend_request(&self, from: UserId) -> Result<()> {
        self.answer_friend_request(from, "accept").await
    }

    /// Decline `from`'s request. They're never told; to them it still shows as sent
    /// until it expires. One that's no longer waiting is refused as by
    /// [`accept_friend_request`](Self::accept_friend_request).
    pub async fn decline_friend_request(&self, from: UserId) -> Result<()> {
        self.answer_friend_request(from, "decline").await
    }

    async fn answer_friend_request(&self, from: UserId, answer: &str) -> Result<()> {
        self.need_friends()?;
        let path = format!("/v1/friends/requests/{from}/{answer}");
        let sent = self.shared.api.send(reqwest::Method::POST, &path).await;
        let done = match sent.map_err(ClientError::from) {
            Err(ClientError::NotFound) => Err(ClientError::Refused(REQUEST_GONE.into())),
            Err(e) => return Err(e),
            Ok(_) => Ok(()),
        };
        self.shared.friends_after_change().await;
        done
    }

    /// Cancel a request you sent, by its id (`OutgoingFriendRequestDto::id`).
    pub async fn cancel_friend_request(&self, id: FriendRequestId) -> Result<()> {
        self.need_friends()?;
        let path = format!("/v1/friends/requests/{id}");
        self.shared.api.send(reqwest::Method::DELETE, &path).await?;
        self.shared.friends_after_change().await;
        Ok(())
    }

    /// Stop being friends with `user`. You stop seeing each other's status unless you
    /// share a workspace or a conversation. A direct connection with them ends at once,
    /// before the server is told; if you two may still have one, it's made again soon.
    pub async fn remove_friend(&self, user: UserId) -> Result<()> {
        self.need_friends()?;
        self.ensure_not_trying_out()?;
        let _off = self.shared.call_off_direct(Some(user));
        let path = format!("/v1/friends/{user}");
        self.shared.api.send(reqwest::Method::DELETE, &path).await?;
        self.shared.friends_after_change().await;
        Ok(())
    }

    /// Report `from`'s friend request waiting on you to the server's admins (there may
    /// be no workspace in common for moderators to look at). Reporting declines it too:
    /// like a decline, they're never told. A request no longer waiting is refused with
    /// [`REQUEST_GONE`], once the lists have been read again.
    pub async fn report_friend_request(
        &self,
        from: UserId,
        reason: ReportReason,
        note: &str,
    ) -> Result<()> {
        self.need_friends()?;
        let req = ReportRequest {
            message: None,
            user: None,
            friend_request: Some(ReportedFriendRequest { user_id: from }),
            reason,
            note: note.trim().to_owned(),
            // Always the server's admins: the server decides, whatever this says.
            to_instance: false,
            look: None,
        };
        match self
            .shared
            .api
            .report(&req)
            .await
            .map_err(ClientError::from)
        {
            Ok(()) => {}
            Err(ClientError::NotFound) => {
                self.shared.refresh_friends().await?;
                return Err(ClientError::Refused(REQUEST_GONE.into()));
            }
            Err(e) => return Err(e),
        }
        self.shared.refresh_friends().await
    }

    /// Who can send you friend requests, from the server.
    pub async fn friend_requests_from(&self) -> Result<FriendRequestsFrom> {
        self.need_friends()?;
        let r: FriendSettingsDto = self
            .shared
            .api
            .get_json("/v1/account/friend-settings")
            .await?;
        Ok(r.requests_from)
    }

    /// Choose who can send you friend requests. Requests already waiting stay.
    pub async fn set_friend_requests_from(&self, from: FriendRequestsFrom) -> Result<()> {
        self.need_friends()?;
        if !from.is_known() {
            return Err(ClientError::Refused(
                "that choice isn't one this app knows".into(),
            ));
        }
        let body = UpdateFriendSettingsRequest {
            requests_from: from,
        };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, "/v1/account/friend-settings", &body)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_name_loses_its_spaces_and_one_at_sign_only() {
        assert_eq!(typed("  @Mira ").unwrap(), "Mira");
        assert_eq!(typed("mira").unwrap(), "mira");
        assert_eq!(typed("@ mira").unwrap(), " mira", "the rest stays as typed");
        assert_eq!(typed("@@mira").unwrap(), "@mira");
        assert!(matches!(typed(" @ "), Err(ClientError::Refused(_))));
    }

    #[test]
    fn only_you_blocked_them_says_it_was_your_block() {
        use crate::api::ApiError;
        use yapp_protocol::http::ErrorCode;
        let status = |code| ApiError::Status {
            status: 403,
            code,
            message: "nope".into(),
            retry_after_s: None,
            limit: None,
            user_id: None,
        };
        match send_refusal(status(ErrorCode::YouBlockedThem)) {
            ClientError::Refused(why) => assert!(why.contains("blocked"), "{why}"),
            other => panic!("{other:?}"),
        }
        for code in [ErrorCode::Forbidden, ErrorCode::FriendRequestRefused] {
            match send_refusal(status(code)) {
                ClientError::Refused(why) => assert_eq!(why, REFUSED),
                other => panic!("{other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn who_isnt_a_friend_is_only_known_once_the_list_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let c = ClientHandle::open_offline(&dir.path().join("c.sqlite3"), UserId::new())
            .await
            .unwrap();
        let someone = UserId::new();
        assert_eq!(c.shared.knows_friend(someone), None);
        c.shared.hold_friends(Some(empty())).await.unwrap();
        assert_eq!(c.shared.knows_friend(someone), Some(false));
        // A friend made while away isn't in it yet.
        connected(&c.shared, true);
        assert_eq!(c.shared.knows_friend(someone), None);
    }

    #[tokio::test]
    async fn a_burst_of_changes_reads_the_lists_at_most_twice() {
        let dir = tempfile::tempdir().unwrap();
        let c = ClientHandle::open_offline(&dir.path().join("c.sqlite3"), UserId::new())
            .await
            .unwrap();
        // Nothing runs until this test waits, so all 50 come while the first is pending.
        for _ in 0..50 {
            changed(&c.shared);
        }
        let idle = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while c.shared.friends.refetch().running {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(idle.is_ok());
        assert_eq!(c.shared.friends.fetches.load(Ordering::Relaxed), 2);
        changed(&c.shared);
        let idle = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while c.shared.friends.refetch().running {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(idle.is_ok());
        assert_eq!(
            c.shared.friends.fetches.load(Ordering::Relaxed),
            3,
            "a change after it settles reads again"
        );
    }

    /// Opened with no server: lists from the cache, and nothing asked of anyone.
    #[tokio::test]
    async fn without_a_server_that_has_friends_nothing_is_sent_and_the_cache_still_shows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let me = UserId::new();
        let lists = FriendsResponse {
            friends: vec![yapp_protocol::friends::FriendDto {
                user: yapp_protocol::http::UserDto {
                    id: UserId::new(),
                    username: "mira".into(),
                    display_name: "Mira".into(),
                    avatar: None,
                    bot: false,
                },
                since: time::OffsetDateTime::UNIX_EPOCH,
            }],
            incoming: Vec::new(),
            outgoing: Vec::new(),
        };
        {
            let cache = Cache::open(&path).unwrap();
            cache.store_friends(Some(&lists)).await.unwrap();
        }
        let c = ClientHandle::open_offline(&path, me).await.unwrap();
        assert_eq!(c.friend_lists(), lists, "restored from the cache");
        assert!(!c.server_has_friends());
        assert!(matches!(
            c.send_friend_request("mira").await,
            Err(ClientError::ServerOutdated)
        ));
        assert!(matches!(
            c.friend_requests_from().await,
            Err(ClientError::ServerOutdated)
        ));
        assert!(matches!(
            c.report_friend_request(UserId::new(), ReportReason::Spam, "")
                .await,
            Err(ClientError::ServerOutdated)
        ));

        // A server without them: forgotten, here and in the cache.
        let mut events = c.events();
        connected(&c.shared, false);
        let told = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Ok(ClientEvent::FriendsChanged) = events.recv().await {
                    break;
                }
            }
        })
        .await;
        assert!(told.is_ok());
        assert!(c.friend_lists().friends.is_empty());
        assert!(matches!(
            c.remove_friend(lists.friends[0].user.id).await,
            Err(ClientError::ServerOutdated)
        ));
        assert_eq!(c.shared.cache.friends().unwrap(), None);
    }
}
