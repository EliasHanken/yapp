//! Your passkeys (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md): signing in with
//! Touch ID, Windows Hello or a security key. Here: adding one, the list, naming and
//! removing, and hearing that one was added elsewhere.
//!
//! Adding goes through a page of the server's in the person's own browser:
//! [`ClientHandle::start_adding_passkey`] asks for the page and listens on this computer
//! ([`hand_back`]); the app opens [`PasskeyPage::address`]; and
//! [`ClientHandle::finish_adding_passkey`] waits for what the page hands back.
//!
//! Signing in goes the same way ([`sign_in`]).
//!
//! The list is held here, read on connecting and again whenever the server says it
//! changed. This device remembers the passkeys its owner knows of, so one added on
//! another device is told once ([`ClientHandle::take_passkeys_added`]), also if this one
//! was away when it happened. A device that never read the list tells of those added
//! lately ([`NEWS`]): signing a device out makes it forget, so nobody can hide a new
//! passkey by signing out the owner's other devices.

mod hand_back;
mod sign_in;
mod whose;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use reqwest::Method;
use time::OffsetDateTime;
use tokio::time::Instant;
use url::Url;
use yapp_domain::{DisplayName, DisplayNameError, PasskeyId};
use yapp_protocol::http::ErrorCode;
use yapp_protocol::passkeys::{
    AddPasskeyRequest, MAX_NAME_CHARS, PAGE_SECONDS, PasskeyDto, PasskeyPageResponse,
    PasskeysResponse, RemovePasskeyRequest, RenamePasskeyRequest,
};

use crate::api::ApiError;
use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, Result};
use crate::fetching::fetch_until_held;
use crate::server_address::is_this_computer;
use hand_back::Listener;
pub use sign_in::PasskeySignIn;

/// The preference holding the ids of the passkeys the owner knows of, as JSON.
const KNOWN: &str = "passkeys.known";

/// How long a passkey is news on a device that never read the list.
const NEWS: time::Duration = time::Duration::days(7);

/// How much longer than the page lasts the app listens: what was pressed at the last
/// moment still arrives.
const GRACE: Duration = Duration::from_secs(10);

/// Your passkeys as last heard.
pub(crate) struct Passkeys {
    held: Mutex<Held>,
    /// One read of the list at a time, so an older answer never replaces a newer one,
    /// and none while one is being added here, so it's known before it's read.
    reading: tokio::sync::Mutex<()>,
    /// Signing in with a recovery code removed them; taken once.
    pub(crate) removed: AtomicBool,
}

#[derive(Default)]
struct Held {
    /// Whether the server has passkeys; `None` until connected once.
    offered: Option<bool>,
    /// The list; `None` until read.
    list: Option<Vec<PasskeyDto>>,
    /// The ones the owner knows of; `None` on a device that never read the list.
    known: Option<Vec<PasskeyId>>,
    /// The ones added here before the list was first read.
    added_here: Vec<PasskeyId>,
}

impl Passkeys {
    /// What this device knew last time, from `cache`.
    pub(crate) fn restored(cache: &Cache) -> Self {
        let known = cache.pref(KNOWN).unwrap_or_else(|e| {
            tracing::debug!(error = %e, "reading the known passkeys failed");
            None
        });
        let known = known.and_then(|ids| serde_json::from_str(&ids).ok());
        Passkeys {
            held: Mutex::new(Held {
                known,
                ..Held::default()
            }),
            reading: Default::default(),
            removed: Default::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Shared {
    async fn refresh_passkeys(&self) -> Result<Vec<PasskeyDto>> {
        let _turn = self.passkeys.reading.lock().await;
        self.read_passkeys().await
    }

    /// Read the list, hold it, and say if it changed. The caller holds `reading`.
    async fn read_passkeys(&self) -> Result<Vec<PasskeyDto>> {
        let read: PasskeysResponse = self.api.get_json("/v1/account/passkeys").await?;
        let list = read.passkeys;
        let mut held = self.passkeys.held();
        if held.known.is_none() {
            let known = known_at_first(&list, &held.added_here, OffsetDateTime::now_utc());
            self.know(&mut held, known);
        }
        if !list.iter().any(|p| p.works) {
            self.passkey_here(false);
        }
        if held.list.as_ref() != Some(&list) {
            held.list = Some(list.clone());
            let _ = self.events.send(ClientEvent::PasskeysChanged);
        }
        Ok(list)
    }

    /// Keep whether a passkey was made or used on this computer for this server: signing in
    /// starts with it. Which one isn't kept, so it holds until none is left.
    pub(crate) fn passkey_here(&self, here: bool) {
        let kept = (self.known_servers.as_ref()).map(|k| k.set_passkey(self.api.base(), here));
        if let Some(Err(e)) = kept {
            tracing::warn!(error = %e, "keeping that a passkey was used here failed");
        }
    }

    /// The owner knows of `ids` now, and no others. One that can't be written is told
    /// again after a restart: better twice than never.
    fn know(&self, held: &mut Held, ids: Vec<PasskeyId>) {
        let written = serde_json::to_string(&ids)
            .map_err(|e| ClientError::Corrupt(e.to_string()))
            .and_then(|json| self.cache.queue_pref(KNOWN, &json));
        if let Err(e) = written {
            tracing::debug!(error = %e, "keeping the known passkeys failed");
        }
        held.known = Some(ids);
    }

    /// After a change of yours, read the list so it's current when the change returns. A
    /// failed read doesn't undo the change: `passkeys.changed` brings the list soon.
    async fn passkeys_after_change(&self) {
        if let Err(e) = self.refresh_passkeys().await {
            tracing::debug!(error = %e, "reading passkeys after a change failed");
        }
    }
}

/// What the owner knows of `list` on a device that never read it: what was `added_here`,
/// and what isn't [`NEWS`] any more.
fn known_at_first(
    list: &[PasskeyDto],
    added_here: &[PasskeyId],
    now: OffsetDateTime,
) -> Vec<PasskeyId> {
    list.iter()
        .filter(|p| added_here.contains(&p.id) || now - p.created_at > NEWS)
        .map(|p| p.id)
        .collect()
}

/// After `ready`: note whether the server has passkeys (`has`), and read the list in the
/// background, since a change made while away wasn't heard.
pub(crate) fn connected(sh: &Arc<Shared>, has: bool) {
    sh.passkeys.held().offered = Some(has);
    if has {
        changed(sh);
    }
}

/// The list changed, or may have: read it in the background, again until it's read, so
/// one added elsewhere is told.
pub(crate) fn changed(sh: &Arc<Shared>) {
    fetch_until_held(sh, "passkeys", |sh| async move {
        sh.refresh_passkeys().await.map(drop)
    });
}

/// A page a passkey is made or used on: this computer listens for what it hands back.
/// Dropped, it stops.
pub struct PasskeyPage {
    address: String,
    listener: Listener,
    until: Instant,
}

impl PasskeyPage {
    /// The page `server` made for `listener`.
    fn new(made: PasskeyPageResponse, server: &Url, listener: Listener) -> Result<PasskeyPage> {
        let lasts = Duration::from_secs(made.expires_in_s.min(PAGE_SECONDS));
        Ok(PasskeyPage {
            address: listener.way_to(page_to_open(made.url, server)?),
            listener,
            until: Instant::now() + lasts + GRACE,
        })
    }

    /// What to open in the person's browser. Secret while it lasts: never show or log it,
    /// and open it with the system's own call, not a command of ours.
    pub fn address(&self) -> &str {
        &self.address
    }
}

impl std::fmt::Debug for PasskeyPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasskeyPage").finish_non_exhaustive()
    }
}

/// `address` if it's one to open for a passkey: https, or this computer's own. Browsers
/// give passkeys to nothing else, and a server mustn't have the app open what it likes.
/// Nor is it opened at another address than `server`'s, where its code would be dropped
/// ([`hand_back`]): the person hears where to go before their passkey is asked for. What's
/// returned is the address as it was read, not as it was written: reading leaves out line
/// breaks and tabs.
fn page_to_open(address: String, server: &Url) -> Result<String> {
    let opens = |url: &Url| {
        let local = is_this_computer(url);
        let plain = url.username().is_empty() && url.password().is_none();
        plain && (url.scheme() == "https" || (url.scheme() == "http" && local))
    };
    match Url::parse(&address).ok().filter(opens) {
        None => Err(ClientError::Server(
            "it gave an address that can't be opened".into(),
        )),
        Some(url) if url.origin() != server.origin() => Err(ClientError::PasskeysElsewhere(
            // Only where: the rest is the page's secret.
            url.join("/")
                .map_err(|e| ClientError::Server(e.to_string()))?,
        )),
        Some(url) => Ok(url.into()),
    }
}

/// A passkey's name as the server takes it, or why not.
fn checked_name(typed: &str) -> Result<String> {
    let too_long = || format!("Keep the name to {MAX_NAME_CHARS} characters.");
    let name = DisplayName::parse(typed).map_err(|e| {
        ClientError::Refused(match e {
            DisplayNameError::Empty => "Give the passkey a name.".into(),
            DisplayNameError::TooLong => too_long(),
            DisplayNameError::Control => "The name can't hold hidden characters.".into(),
        })
    })?;
    match name.as_str().chars().count() > MAX_NAME_CHARS {
        true => Err(ClientError::Refused(too_long())),
        false => Ok(name.as_str().to_owned()),
    }
}

/// A wrong password says so; the rest as usual.
fn refusal(e: ApiError) -> ClientError {
    match e {
        ApiError::Status {
            code: ErrorCode::WrongPassword,
            ..
        } => ClientError::WrongPassword,
        other => other.into(),
    }
}

impl ClientHandle {
    /// Whether the server has passkeys (`passkeys.v1`: its operator set a domain for
    /// them), as of the last connection: offer them only then; false until connected once.
    pub fn server_has_passkeys(&self) -> bool {
        self.server_said_passkeys() == Some(true)
    }

    /// The same, with `None` until connected once: whether there are any to lose isn't
    /// known then.
    pub fn server_said_passkeys(&self) -> Option<bool> {
        self.shared.passkeys.held().offered
    }

    /// Pretend the last connection said whether the server has them, and `list` was read,
    /// for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_passkeys(&self, has: bool, list: Option<Vec<PasskeyDto>>) {
        let mut held = self.shared.passkeys.held();
        held.offered = Some(has);
        held.known.get_or_insert_default();
        held.list = list;
    }

    /// Asked of a server without them, nothing is sent.
    fn need_passkeys(&self) -> Result<()> {
        match self.server_has_passkeys() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// Your passkeys, oldest first, as last heard; `None` until read.
    /// [`ClientEvent::PasskeysChanged`] says when they changed.
    pub fn passkeys(&self) -> Option<Vec<PasskeyDto>> {
        self.shared.passkeys.held().list.clone()
    }

    /// Your passkeys, read from the server now.
    pub async fn refresh_passkeys(&self) -> Result<Vec<PasskeyDto>> {
        self.need_passkeys()?;
        self.shared.refresh_passkeys().await
    }

    /// Start adding a passkey, with your password and, when two-step sign-in is on, your
    /// code as typed: open its page in the browser, and wait with
    /// [`Self::finish_adding_passkey`].
    pub async fn start_adding_passkey(
        &self,
        password: &str,
        code: Option<&str>,
    ) -> Result<PasskeyPage> {
        self.ensure_not_trying_out()?;
        self.need_passkeys()?;
        let code = code.map(crate::two_factor::checked_code).transpose()?;
        let server = self.shared.api.base();
        let listener = Listener::open(server).await?;
        let req = AddPasskeyRequest {
            password: password.to_owned(),
            code,
            hand_back: listener.hand_back(),
        };
        let made: PasskeyPageResponse = self
            .shared
            .api
            .ask_json(Method::POST, "/v1/account/passkeys/pages", &req)
            .await
            .map_err(refusal)?;
        PasskeyPage::new(made, server, listener)
    }

    /// Wait for the page to hand back, and add the passkey. Dropping this stops waiting.
    /// The new one is in [`Self::passkeys`] when it returns, called
    /// [`yapp_protocol::passkeys::DEFAULT_NAME`] until you name it.
    pub async fn finish_adding_passkey(&self, page: PasskeyPage) -> Result<PasskeyDto> {
        let sh = &self.shared;
        page.listener
            .finish_with(page.until, |req| async move {
                let _turn = sh.passkeys.reading.lock().await;
                let made: PasskeyDto = sh
                    .api
                    .ask_json(Method::POST, "/v1/account/passkeys/finish", &req)
                    .await?;
                {
                    let mut held = sh.passkeys.held();
                    match held.known.clone() {
                        Some(mut known) => {
                            known.push(made.id);
                            sh.know(&mut held, known);
                        }
                        None => held.added_here.push(made.id),
                    }
                }
                sh.passkey_here(true);
                if let Err(e) = sh.read_passkeys().await {
                    tracing::debug!(error = %e, "reading passkeys after adding one failed");
                }
                Ok(made)
            })
            .await
    }

    /// Call the passkey `id` `name` (trimmed).
    pub async fn rename_passkey(&self, id: PasskeyId, name: &str) -> Result<PasskeyDto> {
        let req = RenamePasskeyRequest {
            name: checked_name(name)?,
        };
        let path = format!("/v1/account/passkeys/{id}");
        let named = self.shared.api.ask_json(Method::PATCH, &path, &req).await?;
        self.shared.passkeys_after_change().await;
        Ok(named)
    }

    /// Remove the passkey `id`, with your password: it signs in no more. Its other half
    /// stays on the device or key that made it, where only its owner can delete it.
    pub async fn remove_passkey(&self, id: PasskeyId, password: &str) -> Result<()> {
        let req = RemovePasskeyRequest {
            password: password.to_owned(),
        };
        let path = format!("/v1/account/passkeys/{id}/remove");
        self.shared
            .api
            .send_json(Method::POST, &path, &req)
            .await
            .map_err(refusal)?;
        self.shared.passkeys_after_change().await;
        Ok(())
    }

    /// The passkeys added somewhere else since this device last looked, or lately if it
    /// never did: say so, once. Then none. Ask when it can be seen: they count as told
    /// from here on.
    pub fn take_passkeys_added(&self) -> Vec<PasskeyDto> {
        let mut held = self.shared.passkeys.held();
        let (Some(list), Some(known)) = (&held.list, &held.known) else {
            return Vec::new();
        };
        let is_new = |p: &&PasskeyDto| !known.contains(&p.id);
        let added: Vec<_> = list.iter().filter(is_new).cloned().collect();
        if !added.is_empty() {
            let all = list.iter().map(|p| p.id).collect();
            self.shared.know(&mut held, all);
        }
        added
    }

    /// Signing in with a recovery code just now removed your passkeys (whoever took the
    /// account may have added one): say so, once. Then `false`.
    pub fn take_passkeys_removed(&self) -> bool {
        self.shared.passkeys.removed.swap(false, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_page_a_browser_would_take_a_passkey_on_is_opened() {
        for opens in [
            "https://chat.example.org/passkeys/abc",
            "http://localhost:7411/passkeys/abc",
            "http://127.0.0.1:7411/passkeys/abc",
        ] {
            let server = Url::parse(opens).unwrap().join("/").unwrap();
            assert_eq!(page_to_open(opens.into(), &server).unwrap(), opens);
        }
        let server = Url::parse("https://chat.example.org").unwrap();
        for not in [
            "http://chat.example.org/passkeys/abc",
            "file:///etc/hosts",
            "yapp://join/abc",
            "https://chat.example.org@other.example/passkeys/abc",
            "/passkeys/abc",
            "",
        ] {
            let e = page_to_open(not.into(), &server).unwrap_err();
            assert!(matches!(e, ClientError::Server(_)), "{not}: {e:?}");
        }
    }

    #[test]
    fn whats_opened_is_the_address_that_was_checked() {
        let server = Url::parse("https://chat.example.org").unwrap();
        for written in [
            "https://chat.example.org/passkeys/a\r\nb\tc",
            "\n https://chat.example.org/pass\r\nkeys/abc\t\u{0} ",
            "https://chat.\texample.org/passkeys/ab\nc",
        ] {
            let opened = page_to_open(written.into(), &server).unwrap();
            assert_eq!(
                opened, "https://chat.example.org/passkeys/abc",
                "{written:?}"
            );
        }
    }

    #[test]
    fn a_page_at_another_address_isnt_opened_and_says_where() {
        let old = Url::parse("https://old.example.org").unwrap();
        let page = "https://chat.example.org/passkeys/abc?a#b";
        let e = page_to_open(page.into(), &old).unwrap_err();
        let said = "passkeys here work at https://chat.example.org; sign in there to use them";
        assert_eq!(e.to_string(), said);
        let ClientError::PasskeysElsewhere(at) = e else {
            panic!("{e:?}");
        };
        assert_eq!(at.as_str(), "https://chat.example.org/", "not the page");
        let local = "http://localhost:7171/passkeys/abc";
        let here = Url::parse("http://127.0.0.1:7171").unwrap();
        assert!(page_to_open(local.into(), &here).is_err());
    }

    #[test]
    fn a_first_read_leaves_out_only_what_was_added_lately_elsewhere() {
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(1_000);
        let added = |days| PasskeyDto {
            id: PasskeyId::new(),
            name: "Desk".into(),
            created_at: now - time::Duration::days(days),
            last_used_at: None,
            works: true,
        };
        // The last one by a server whose clock is ahead.
        let list = [added(8), added(6), added(0), added(-1)];
        let here = [list[2].id];
        assert_eq!(known_at_first(&list, &here, now), [list[0].id, list[2].id]);
    }

    #[test]
    fn a_name_is_trimmed_and_short() {
        assert_eq!(checked_name(" Desk ").unwrap(), "Desk");
        assert_eq!(checked_name(&"é".repeat(40)).unwrap(), "é".repeat(40));
        for (typed, why) in [
            ("", "Give the passkey a name."),
            (&*"é".repeat(41), "Keep the name to 40 characters."),
            ("a\u{7}b", "The name can't hold hidden characters."),
        ] {
            assert_eq!(checked_name(typed).unwrap_err().to_string(), why);
        }
    }
}
