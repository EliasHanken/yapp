//! Blocking people and limits on new conversations (M1 slice 9). A block in either
//! direction also hides each one's presence and status sentence from the other (Friends
//! slice 1a).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, PW, Ws, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, ClientMessageId, Status, UserId};
use yapp_protocol::gateway::{PresenceEntry, ServerFrame};
use yapp_protocol::http::{ListBlocksResponse, MessageDto, OpenDirectResponse, ProfileDto};
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::testing::{add_member, insert_user};

impl Ctx {
    async fn block(&self, token: &str, user: UserId, on: bool) -> StatusCode {
        let url = self.url(&format!("/v1/account/blocks/{user}"));
        let req = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        req.bearer_auth(token).send().await.unwrap().status()
    }

    async fn dm(&self, token: &str, with: &[UserId]) -> reqwest::Response {
        self.post_json(token, "/v1/dms", &json!({ "user_ids": with }))
            .await
    }

    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> StatusCode {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        self.post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await
            .status()
    }

    async fn blocked(&self, token: &str) -> Vec<UserId> {
        let l: ListBlocksResponse = self
            .get(token, "/v1/account/blocks")
            .await
            .json()
            .await
            .unwrap();
        l.users.into_iter().map(|u| u.id).collect()
    }

    /// Another member of workspace A, signed in.
    async fn colleague(&self, name: &str) -> (UserId, String) {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        add_member(&self.pool, self.s.ws_a, id, "member").await;
        (id, self.login(name).await)
    }

    /// A presence connection that takes sentences, and the snapshot it starts with.
    async fn presence(&self, token: &str) -> (Ws, Vec<PresenceEntry>) {
        let mut ws = self.gateway_with(token, PRESENCE).await;
        let snapshot = next_matching(&mut ws, "presence.snapshot", |f| match f {
            ServerFrame::PresenceSnapshot { statuses } => Some(statuses),
            _ => None,
        })
        .await;
        (ws, snapshot)
    }

    async fn choose(&self, token: &str, presence: &str) {
        let r = self
            .http
            .put(self.url("/v1/account/presence"))
            .bearer_auth(token)
            .json(&json!({ "presence": presence }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn extras(&self, token: &str, body: serde_json::Value) {
        let r = self
            .http
            .patch(self.url("/v1/account/profile"))
            .bearer_auth(token)
            .header("yapp-features", EXTRAS)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{body}");
    }

    async fn sentence(&self, token: &str, text: &str) {
        self.extras(token, json!({ "status_text": text })).await;
    }

    async fn profile_of(&self, token: &str, user: UserId) -> ProfileDto {
        let r = self
            .http
            .get(self.url(&format!("/v1/users/{user}/profile")))
            .bearer_auth(token)
            .header("yapp-features", EXTRAS)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }
}

const EXTRAS: &str = "profile_extras.v1";
const PRESENCE: &[&str] = &["resume.v1", "presence.v1", EXTRAS];

/// The first `presence.updated` about `user` within two seconds.
async fn update_about(ws: &mut Ws, user: UserId) -> PresenceEntry {
    next_matching(ws, "presence.updated", |f| match f {
        ServerFrame::PresenceUpdated(e) if e.user_id == user => Some(e),
        _ => None,
    })
    .await
}

/// No presence frame about `user` for a while; other frames are skipped.
async fn nothing_about(ws: &mut Ws, user: UserId, why: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(t) = frame
            && let Ok(Some(ServerFrame::PresenceUpdated(e))) = ServerFrame::decode(&t)
        {
            assert_ne!(e.user_id, user, "{why}: got {e:?}");
        }
    }
}

fn ids(statuses: &[PresenceEntry]) -> Vec<UserId> {
    let mut ids: Vec<_> = statuses.iter().map(|e| e.user_id).collect();
    ids.sort();
    ids
}

fn sorted(mut ids: Vec<UserId>) -> Vec<UserId> {
    ids.sort();
    ids
}

fn text(entry: &PresenceEntry) -> Option<&str> {
    entry.status_text.as_ref().map(|t| t.text.as_str())
}

#[sqlx::test(migrations = "./migrations")]
async fn blocking_someone_stops_direct_messages_both_ways(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm: OpenDirectResponse = c.dm(&alice, &[c.s.bob]).await.json().await.unwrap();
    let ch = dm.direct.id;
    let body = json!({"client_message_id": ClientMessageId::new(), "body": "hi"});
    let r = c
        .post_json(&bob, &format!("/v1/channels/{ch}/messages"), &body)
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let bob_msg = r.json::<MessageDto>().await.unwrap().id;

    assert_eq!(c.block(&alice, c.s.bob, true).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.say(&bob, ch, "hello?").await,
        StatusCode::FORBIDDEN,
        "bob can't reach alice"
    );
    assert_eq!(
        c.say(&alice, ch, "one more thing").await,
        StatusCode::FORBIDDEN,
        "unblock first"
    );
    assert_eq!(
        c.dm(&bob, &[c.s.alice]).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.say(&bob, c.s.a_general, "workspace channels are shared space")
            .await,
        StatusCode::CREATED
    );

    let r = c
        .http
        .patch(c.url(&format!("/v1/channels/{ch}/messages/{bob_msg}")))
        .bearer_auth(&bob)
        .json(&json!({"body": "something worse"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r.status(),
        StatusCode::FORBIDDEN,
        "nor rewrite what's there"
    );

    assert_eq!(
        c.block(&alice, c.s.bob, false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.say(&bob, ch, "friends again").await, StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn your_blocks_are_yours_alone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(c.block(&alice, c.s.bob, true).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.block(&alice, c.s.bob, true).await,
        StatusCode::NO_CONTENT,
        "again is fine"
    );
    assert_eq!(c.blocked(&alice).await, vec![c.s.bob]);
    assert!(
        c.blocked(&bob).await.is_empty(),
        "bob's list says nothing of alice's"
    );
    assert_eq!(
        c.block(&alice, c.s.alice, true).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.block(&alice, UserId::new(), true).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.block(&alice, c.s.carol, true).await,
        StatusCode::NOT_FOUND,
        "someone you share nothing with looks the same as no one"
    );
    assert_eq!(
        c.block(&alice, c.s.carol, false).await,
        StatusCode::NO_CONTENT,
        "not blocked"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn new_conversations_are_limited_but_reopening_is_free(pool: PgPool) {
    let config = Config {
        new_conversations_per_user: (2, Duration::from_secs(3600)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let hash = hash_password(PW).unwrap();
    let mut others = vec![c.s.bob];
    for name in ["dave", "erin"] {
        let id = insert_user(&c.pool, name, &hash).await;
        add_member(&c.pool, c.s.ws_a, id, "member").await;
        others.push(id);
    }
    let alice = c.login("alice").await;
    assert_eq!(c.dm(&alice, &[others[0]]).await.status(), StatusCode::OK);
    assert_eq!(
        c.dm(&alice, &[others[0]]).await.status(),
        StatusCode::OK,
        "reopening"
    );
    assert_eq!(c.dm(&alice, &[others[1]]).await.status(), StatusCode::OK);
    assert_eq!(
        c.dm(&alice, &[others[2]]).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "a third new one within the hour"
    );
    assert_eq!(
        c.dm(&alice, &[others[1]]).await.status(),
        StatusCode::OK,
        "old ones still open"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_takes_away_what_you_may_send_in_a_one_to_one_call(pool: PgPool) {
    use yapp_server::authz::{MediaRights, media_rights};
    let c = Ctx::new(pool.clone()).await;
    let (alice, _bob) = (c.login("alice").await, c.login("bob").await);
    let dm: OpenDirectResponse = c.dm(&alice, &[c.s.bob]).await.json().await.unwrap();
    let ch = dm.direct.id;
    let mut conn = pool.acquire().await.unwrap();
    let all = MediaRights {
        join: true,
        speak: true,
        share_screen: true,
        camera: true,
        share_terminal: true,
        watch_terminal: true,
        ..MediaRights::default()
    };
    let none = MediaRights::default();
    let rights = async |who| {
        media_rights(&mut pool.acquire().await.unwrap(), who, ch)
            .await
            .unwrap()
    };
    assert_eq!(rights(c.s.bob).await, all);

    assert_eq!(c.block(&alice, c.s.bob, true).await, StatusCode::NO_CONTENT);
    assert_eq!(rights(c.s.bob).await, none, "blocked: nothing, either way");
    assert_eq!(rights(c.s.alice).await, none);
    let general = media_rights(&mut conn, c.s.bob, c.s.a_general)
        .await
        .unwrap();
    assert_eq!(
        general, all,
        "a block doesn't reach shared workspace channels"
    );
    let outsider = media_rights(&mut conn, c.s.carol, c.s.a_general)
        .await
        .unwrap();
    assert_eq!(outsider, none, "nor rights where you can't read");
    assert_eq!(
        c.block(&alice, c.s.bob, false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(rights(c.s.bob).await, all);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_hides_your_presence_from_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let (at, bt) = (c.login("alice").await, c.login("bob").await);
    let (dave, dt) = c.colleague("dave").await;
    let train =
        json!({ "status_text": "On a train", "local_time": true, "utc_offset_minutes": 60 });
    c.extras(&at, train).await;
    c.sentence(&bt, "Lunch").await;
    let (mut bob_ws, _) = c.presence(&bt).await;
    let (mut dave_ws, _) = c.presence(&dt).await;
    let (mut alice_ws, seen) = c.presence(&at).await;
    assert_eq!(ids(&seen), sorted(vec![bob, dave]));
    let online = update_about(&mut bob_ws, alice).await;
    update_about(&mut dave_ws, alice).await;
    assert_eq!(
        (online.status, text(&online)),
        (Status::Online, Some("On a train"))
    );

    assert_eq!(c.block(&at, bob, true).await, StatusCode::NO_CONTENT);
    let gone = update_about(&mut bob_ws, alice).await;
    assert_eq!(
        (gone.status, gone.status_text),
        (Status::Offline, None),
        "the blocker goes offline for them"
    );
    let gone = update_about(&mut alice_ws, bob).await;
    assert_eq!(
        (gone.status, gone.status_text),
        (Status::Offline, None),
        "and they for the blocker"
    );
    nothing_about(&mut dave_ws, alice, "dave sees no change").await;

    // From now on neither hears of the other's changes; dave hears of both.
    c.choose(&at, "do_not_disturb").await;
    assert_eq!(
        update_about(&mut dave_ws, alice).await.status,
        Status::DoNotDisturb
    );
    nothing_about(&mut bob_ws, alice, "bob is blocked").await;
    c.sentence(&bt, "Back soon").await;
    assert_eq!(
        text(&update_about(&mut dave_ws, bob).await),
        Some("Back soon")
    );
    nothing_about(&mut alice_ws, bob, "alice blocked bob").await;
    drop(alice_ws);
    assert_eq!(
        update_about(&mut dave_ws, alice).await.status,
        Status::Offline
    );
    nothing_about(&mut bob_ws, alice, "leaving isn't shown either").await;

    // Profiles still show who they are, without the sentence or the local time.
    let seen = c.profile_of(&bt, alice).await;
    assert_eq!(
        (seen.user.id, seen.status_text, seen.utc_offset_minutes),
        (alice, None, None)
    );
    assert_eq!(c.profile_of(&dt, alice).await.utc_offset_minutes, Some(60));
    c.extras(&at, json!({ "display_name": "Alice B" })).await;
    let renamed = next_matching(&mut bob_ws, "user.updated", |f| match f {
        ServerFrame::UserUpdated { user } if user.id == alice => Some(user),
        _ => None,
    })
    .await;
    assert_eq!(
        renamed.display_name, "Alice B",
        "a new name still reaches them"
    );
    let seen = c.profile_of(&at, bob).await;
    assert_eq!((seen.user.id, seen.status_text), (bob, None));
    assert_eq!(
        c.profile_of(&dt, bob)
            .await
            .status_text
            .map(|t| t.text)
            .as_deref(),
        Some("Back soon"),
        "others still see it"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_keeps_them_out_of_your_snapshot_both_ways(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let (at, bt) = (c.login("alice").await, c.login("bob").await);
    let (_, dt) = c.colleague("dave").await;
    c.sentence(&at, "On a train").await;
    // The one blocked blocks back: it doesn't matter who blocks whom.
    assert_eq!(c.block(&bt, alice, true).await, StatusCode::NO_CONTENT);

    let (mut alice_ws, seen) = c.presence(&at).await;
    assert!(seen.is_empty(), "no one else is connected yet");
    let (_bob_ws, seen) = c.presence(&bt).await;
    assert!(
        seen.is_empty(),
        "bob blocked alice: her status isn't his to see"
    );
    nothing_about(&mut alice_ws, bob, "bob coming online isn't shown to alice").await;
    drop(alice_ws);
    let (_alice_ws, seen) = c.presence(&at).await;
    assert!(
        seen.is_empty(),
        "nor is bob in alice's snapshot when she reconnects"
    );

    let (_dave_ws, seen) = c.presence(&dt).await;
    assert_eq!(ids(&seen), sorted(vec![alice, bob]), "dave sees both");
    assert!(seen.iter().any(|e| text(e) == Some("On a train")));
    assert_eq!(c.profile_of(&bt, alice).await.status_text, None);
    assert!(c.profile_of(&dt, alice).await.status_text.is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn unblocking_shows_presence_again(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let (at, bt) = (c.login("alice").await, c.login("bob").await);
    c.sentence(&at, "On a train").await;
    c.sentence(&bt, "Lunch").await;
    let (mut bob_ws, _) = c.presence(&bt).await;
    let (mut alice_ws, _) = c.presence(&at).await;
    update_about(&mut bob_ws, alice).await;
    assert_eq!(c.block(&at, bob, true).await, StatusCode::NO_CONTENT);
    update_about(&mut bob_ws, alice).await;
    update_about(&mut alice_ws, bob).await;

    // Both blocked: one lifting theirs shows nothing yet.
    assert_eq!(c.block(&bt, alice, true).await, StatusCode::NO_CONTENT);
    nothing_about(&mut alice_ws, bob, "already hidden").await;
    assert_eq!(c.block(&at, bob, false).await, StatusCode::NO_CONTENT);
    nothing_about(&mut bob_ws, alice, "bob still blocks alice").await;
    nothing_about(&mut alice_ws, bob, "bob still blocks alice").await;

    assert_eq!(c.block(&bt, alice, false).await, StatusCode::NO_CONTENT);
    let back = update_about(&mut bob_ws, alice).await;
    assert_eq!(
        (back.status, text(&back)),
        (Status::Online, Some("On a train"))
    );
    let back = update_about(&mut alice_ws, bob).await;
    assert_eq!((back.status, text(&back)), (Status::Online, Some("Lunch")));
    c.choose(&at, "do_not_disturb").await;
    assert_eq!(
        update_about(&mut bob_ws, alice).await.status,
        Status::DoNotDisturb
    );
    assert!(c.profile_of(&bt, alice).await.status_text.is_some());
    let (_again, seen) = c.presence(&bt).await;
    assert_eq!(ids(&seen), vec![alice], "and in a snapshot");
}

#[sqlx::test(migrations = "./migrations")]
async fn blocking_while_invisible_tells_them_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let (at, bt) = (c.login("alice").await, c.login("bob").await);
    c.choose(&at, "invisible").await;
    let (_alice_ws, _) = c.presence(&at).await;
    let (mut bob_ws, _) = c.presence(&bt).await;
    assert_eq!(c.block(&at, bob, true).await, StatusCode::NO_CONTENT);
    nothing_about(&mut bob_ws, alice, "alice already looked offline").await;
    assert_eq!(c.block(&at, bob, false).await, StatusCode::NO_CONTENT);
    nothing_about(&mut bob_ws, alice, "and still does").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn invisible_with_a_sentence_stays_hidden_under_a_block(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let (at, bt) = (c.login("alice").await, c.login("bob").await);
    let (_, dt) = c.colleague("dave").await;
    c.sentence(&at, "Heads down").await;
    c.choose(&at, "invisible").await;
    let (_alice_ws, _) = c.presence(&at).await;
    let (mut bob_ws, _) = c.presence(&bt).await;
    let (mut dave_ws, _) = c.presence(&dt).await;
    assert_eq!(c.block(&at, bob, true).await, StatusCode::NO_CONTENT);
    nothing_about(&mut bob_ws, alice, "alice looked offline, sentence and all").await;

    c.choose(&at, "online").await;
    let back = update_about(&mut dave_ws, alice).await;
    assert_eq!(
        (back.status, text(&back)),
        (Status::Online, Some("Heads down"))
    );
    nothing_about(&mut bob_ws, alice, "showing again doesn't reach bob").await;
    assert_eq!(c.profile_of(&bt, alice).await.status_text, None);

    c.choose(&at, "invisible").await;
    assert_eq!(c.block(&at, bob, false).await, StatusCode::NO_CONTENT);
    nothing_about(
        &mut bob_ws,
        alice,
        "unblocked while invisible: still offline",
    )
    .await;
    assert_eq!(
        c.profile_of(&bt, alice).await.status_text,
        None,
        "and no sentence while invisible"
    );
}

/// The hub's side: it holds the blocks of everyone connected, and the friendships begun
/// or ended in the last minute, and checks every presence frame against them under its
/// lock, so a watcher list read before a block or an unfriending can't leak.
mod hub {
    use std::collections::HashSet;
    use std::time::Instant;

    use tokio::sync::mpsc::Receiver;
    use yapp_domain::{Presence, Status, UserId};
    use yapp_protocol::gateway::{PresenceEntry, ServerFrame};
    use yapp_server::hub::{Blocks, EncodedFrame, Hub, KillSwitch, Registration, Watchers};

    fn connect(hub: &Hub, user: UserId, blocks: Blocks, as_of: Instant) -> Receiver<EncodedFrame> {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let conn = hub.next_conn_id();
        hub.register(Registration {
            conn,
            user,
            session: yapp_domain::SessionId::new(),
            channels: vec![],
            channels_as_of: as_of,
            tx,
            kill: KillSwitch::new(),
            chosen: Presence::Online.into(),
            presence_rev: 0,
            blocks,
            wants_presence: true,
            wants_voice: false,
            wants_typing: false,
            wants_directory: false,
            wants_calls: false,
            wants_threads: false,
            wants_thread_follows: false,
            wants_forums: false,
            wants_moderation: false,
            wants_reminders: false,
            wants_account: false,
            wants_profile_extras: true,
            wants_dm_requests: false,
            wants_voice_pings: false,
            wants_friends: false,
            wants_direct_calls: false,
            wants_inbox: false,
            wants_voice_host: false,
            wants_soundboard: false,
            wants_thrown: false,
            wants_terminals: false,
            wants_company: false,
            wants_asides: false,
            wants_passkeys: false,
            wants_events: false,
            wants_panels: false,
            wants_later: false,
            wants_games_together: false,
            wants_live_lines: false,
            wants_youtube_cards: false,
        });
        // It has its list: from here on it's told of changes as they happen.
        hub.snapshot(conn, user, &Watchers::now(vec![]), true);
        rx
    }

    fn made(by: UserId) -> Blocks {
        Blocks {
            made: HashSet::from([by]),
            against: HashSet::new(),
        }
    }

    fn against(by: UserId) -> Blocks {
        Blocks {
            made: HashSet::new(),
            against: HashSet::from([by]),
        }
    }

    /// The presence entries queued on `rx`, in order.
    fn told(rx: &mut Receiver<EncodedFrame>) -> Vec<PresenceEntry> {
        let mut out = Vec::new();
        while let Ok(text) = rx.try_recv() {
            if let Ok(Some(ServerFrame::PresenceUpdated(e))) = ServerFrame::decode(&text) {
                out.push(e);
            }
        }
        out
    }

    fn who(statuses: Vec<PresenceEntry>) -> Vec<UserId> {
        statuses.into_iter().map(|e| e.user_id).collect()
    }

    #[test]
    fn a_stale_watcher_list_doesnt_reach_someone_blocked() {
        let hub = Hub::new(8);
        let (alice, bob, carol) = (UserId::new(), UserId::new(), UserId::new());
        let now = Instant::now();
        let mut bob_rx = connect(&hub, bob, against(alice), now);
        let mut carol_rx = connect(&hub, carol, Blocks::default(), now);
        let mut alice_rx = connect(&hub, alice, made(bob), now);
        // As if read from the database before the block: bob is still on it.
        hub.announce_presence(alice, &Watchers::now(vec![bob, carol]));
        hub.announce_presence(bob, &Watchers::now(vec![alice, carol]));
        assert!(told(&mut bob_rx).is_empty(), "bob hears nothing of alice");
        assert!(told(&mut alice_rx).is_empty(), "nor alice of bob");
        assert_eq!(who(told(&mut carol_rx)), vec![alice, bob]);
        assert!(who(hub.statuses(bob, &Watchers::now(vec![alice, carol]), true)).is_empty());
        assert!(!who(hub.statuses(alice, &Watchers::now(vec![bob]), true)).contains(&bob));
        assert_eq!(
            who(hub.statuses(carol, &Watchers::now(vec![alice, bob]), true)),
            vec![alice, bob]
        );
    }

    #[test]
    fn a_block_made_while_connecting_still_counts() {
        let hub = Hub::new(8);
        let (alice, bob) = (UserId::new(), UserId::new());
        let read_at = Instant::now();
        // Both read "no blocks"; the block lands before either registers.
        hub.block_changed(alice, bob, true, true);
        let mut bob_rx = connect(&hub, bob, Blocks::default(), read_at);
        let _alice_rx = connect(&hub, alice, Blocks::default(), read_at);
        hub.announce_presence(alice, &Watchers::now(vec![bob]));
        assert!(told(&mut bob_rx).is_empty());
        assert!(
            hub.statuses(bob, &Watchers::now(vec![alice]), true)
                .is_empty()
        );

        // And an unblock that lands while connecting shows them again: carol read
        // "alice blocked me" before it.
        let carol = UserId::new();
        let read_at = Instant::now();
        hub.block_changed(alice, carol, false, true);
        let mut carol_rx = connect(&hub, carol, against(alice), read_at);
        assert_eq!(
            who(hub.statuses(carol, &Watchers::now(vec![alice]), true)),
            vec![alice]
        );
        hub.set_presence(alice, Presence::DoNotDisturb.into(), 1);
        hub.announce_presence(alice, &Watchers::now(vec![bob, carol]));
        assert_eq!(who(told(&mut carol_rx)), vec![alice]);
        assert!(told(&mut bob_rx).is_empty(), "bob is still blocked");
    }

    #[test]
    fn an_unblock_racing_a_block_back_shows_nothing() {
        let hub = Hub::new(8);
        let (alice, bob) = (UserId::new(), UserId::new());
        let now = Instant::now();
        let mut bob_rx = connect(&hub, bob, against(alice), now);
        let mut alice_rx = connect(&hub, alice, made(bob), now);
        hub.announce_presence(alice, &Watchers::now(vec![]));
        hub.announce_presence(bob, &Watchers::now(vec![]));
        // Bob blocks back, then alice's unblock lands: one block is left.
        hub.block_changed(bob, alice, true, true);
        hub.block_changed(alice, bob, false, true);
        assert!(told(&mut bob_rx).is_empty(), "still blocked by bob");
        assert!(told(&mut alice_rx).is_empty());
        assert!(
            hub.statuses(bob, &Watchers::now(vec![alice]), true)
                .is_empty()
        );

        // The other order: shown, then hidden again, so offline is the last word.
        hub.block_changed(bob, alice, false, true);
        let shown = told(&mut bob_rx);
        assert_eq!((shown.len(), shown[0].status), (1, Status::Online));
        hub.block_changed(alice, bob, true, true);
        hub.block_changed(alice, bob, false, true);
        hub.block_changed(alice, bob, true, true);
        let last = told(&mut bob_rx).pop().unwrap();
        assert_eq!((last.user_id, last.status), (alice, Status::Offline));
    }

    #[test]
    fn a_stale_watcher_list_doesnt_reach_an_ex_friend() {
        let hub = Hub::new(8);
        let (alice, bob, carol) = (UserId::new(), UserId::new(), UserId::new());
        let now = Instant::now();
        let mut bob_rx = connect(&hub, bob, Blocks::default(), now);
        let mut carol_rx = connect(&hub, carol, Blocks::default(), now);
        let _alice_rx = connect(&hub, alice, Blocks::default(), now);
        hub.announce_presence(alice, &Watchers::now(vec![bob]));
        told(&mut bob_rx);
        // Read while alice and bob were friends; the unfriending lands before it's used.
        let stale = Watchers::now(vec![bob]);
        hub.friendship_changed(alice, bob, false, false);
        let ended = told(&mut bob_rx);
        assert_eq!(
            (ended.len(), ended[0].status),
            (1, Status::Offline),
            "told once"
        );
        hub.set_presence(alice, Presence::DoNotDisturb.into(), 1);
        hub.announce_presence(alice, &stale);
        assert!(told(&mut bob_rx).is_empty(), "nothing after it ended");
        assert!(
            hub.statuses(bob, &read_with(alice, &stale), true)
                .is_empty()
        );

        // And a friendship begun after the list was read reaches the new friend.
        let stale = Watchers::now(vec![]);
        hub.friendship_changed(alice, carol, true, false);
        assert_eq!(who(told(&mut carol_rx)), vec![alice], "shown on accepting");
        hub.set_presence(alice, Presence::Online.into(), 2);
        hub.announce_presence(alice, &stale);
        assert_eq!(who(told(&mut carol_rx)), vec![alice], "and kept up to date");
    }

    /// A list holding `user`, read when `stale` was.
    fn read_with(user: UserId, stale: &Watchers) -> Watchers {
        Watchers {
            users: vec![user],
            read_at: stale.read_at,
        }
    }
}
