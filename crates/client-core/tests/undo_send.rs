//! Undo Send (beta slice 9): text you send waits in the outbox for a few seconds, during
//! which you can take it back; nobody else ever sees a message taken back. The hold is
//! this device's only: quitting during it sends the message when the app starts again.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::Cache;
use yapp_client_core::{ClientHandle, ConnectionState, SendOptions, TakeBack, UndoSend};
use yapp_domain::{
    ChannelId, ChannelKind, ClientMessageId, MessageBody, Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::http::{ChannelDto, UserDto, WorkspaceDto};

const T: Duration = support::PATIENCE;

async fn cache_with_channel() -> (tempfile::TempDir, Cache, ChannelId, UserDto) {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
    let (ws, ch) = (WorkspaceId::new(), ChannelId::new());
    cache
        .upsert_directory(
            vec![WorkspaceDto {
                id: ws,
                name: "W".into(),
                role: Role::Member,
                sign_up_allowed: false,
                channels: vec![ChannelDto {
                    id: ch,
                    workspace_id: ws,
                    name: "x".into(),
                    kind: ChannelKind::Public,
                    medium: Default::default(),
                    latest_seq: Seq::ZERO,
                    last_read_seq: Seq::ZERO,
                    topic: String::new(),
                    muted: false,
                    muted_until: None,
                    slow_mode_s: 0,
                    room: None,
                    access: Default::default(),
                    repository: None,
                }],
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                welcome_waits: false,
                everyone_moves: false,
                may_start_rooms: false,
                may_make_events: false,
                everyone_starts_rooms: false,
                everyone_makes_events: false,
                link_cards_off: false,
                games_off: false,
                kept_out: Vec::new(),
                tone: Default::default(),
                soundboard: false,
                standing: None,
                sections: Vec::new(),
                look: Default::default(),
            }],
            vec![],
        )
        .await
        .unwrap();
    let me = UserDto {
        id: UserId::new(),
        username: "me".into(),
        display_name: "me".into(),
        avatar: None,
        bot: false,
    };
    (dir, cache, ch, me)
}

fn body(s: &str) -> MessageBody {
    MessageBody::parse(s).unwrap()
}

#[tokio::test]
async fn a_held_message_waits_out_its_hold_even_on_reconnect() {
    let (_dir, cache, ch, me) = cache_with_channel().await;
    let key = ClientMessageId::new();
    cache
        .enqueue_held(ch, key, body("oops"), me, 100, 5_100)
        .await
        .unwrap();
    assert!(cache.next_outbox(5_099).unwrap().is_empty());
    assert_eq!(cache.next_outbox_due().unwrap(), Some(5_100));
    // Reconnecting makes queued sends due now, but not one still held.
    cache.make_outbox_due(200).await.unwrap();
    assert!(cache.next_outbox(200).unwrap().is_empty());
    let due = cache.next_outbox(5_100).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].client_message_id, key);
}

/// What's shown of it knows until when, and no longer once it's let go or picked.
#[tokio::test]
async fn a_row_says_until_when_its_held() {
    let (_dir, cache, ch, me) = cache_with_channel().await;
    let held = || cache.open_channel(ch).unwrap().rows(0..1).unwrap()[0].held_until_ms;
    let key = ClientMessageId::new();
    (cache.enqueue_held(ch, key, body("oops"), me, 100, 5_100))
        .await
        .unwrap();
    assert_eq!(held(), Some(5_100));
    // The app was closed meanwhile, and starts again.
    cache.release_holds(200).await.unwrap();
    assert_eq!(held(), None);
}

#[tokio::test]
async fn taken_back_during_its_hold_it_is_gone_with_its_text_given_back() {
    let (_dir, cache, ch, me) = cache_with_channel().await;
    let key = ClientMessageId::new();
    cache
        .enqueue_held(ch, key, body("wrong channel"), me, 100, i64::MAX)
        .await
        .unwrap();
    assert_eq!(cache.open_channel(ch).unwrap().len(), 1, "shown, pending");
    let taken = cache.take_back(key).await.unwrap().expect("taken back");
    assert_eq!((taken.body.as_str(), taken.channel), ("wrong channel", ch));
    assert_eq!(cache.open_channel(ch).unwrap().len(), 0);
    assert!(cache.next_outbox(i64::MAX).unwrap().is_empty());
    assert!(cache.take_back(key).await.unwrap().is_none(), "only once");
}

#[tokio::test]
async fn once_the_outbox_has_picked_it_it_cant_be_taken_back_whatever_the_clock_says() {
    let (_dir, cache, ch, me) = cache_with_channel().await;
    let held = ClientMessageId::new();
    // Held until the far future: as if the clock stepped back after the outbox picked it.
    cache
        .enqueue_held(ch, held, body("on its way"), me.clone(), 100, i64::MAX)
        .await
        .unwrap();
    let local_id = cache.open_channel(ch).unwrap().rows(0..1).unwrap()[0].local_id;
    assert!(cache.claim_send(local_id).await.unwrap(), "picked");
    assert!(cache.take_back(held).await.unwrap().is_none());
    assert_eq!(cache.open_channel(ch).unwrap().len(), 1, "still going out");
    // Nor one that was never held.
    let plain = ClientMessageId::new();
    cache
        .enqueue_send(ch, plain, body("plain"), me, 300)
        .await
        .unwrap();
    assert!(cache.take_back(plain).await.unwrap().is_none());
}

#[tokio::test]
async fn a_message_taken_back_after_the_outbox_read_it_isnt_sent() {
    let (_dir, cache, ch, me) = cache_with_channel().await;
    let key = ClientMessageId::new();
    cache
        .enqueue_held(ch, key, body("never"), me, 100, 200)
        .await
        .unwrap();
    let due = cache.next_outbox(200).unwrap();
    assert_eq!(due.len(), 1, "read as due");
    assert!(
        cache.take_back(key).await.unwrap().is_some(),
        "not picked yet"
    );
    assert!(!cache.claim_send(due[0].local_id).await.unwrap(), "gone");
}

#[tokio::test]
async fn a_restart_lets_every_hold_go() {
    let (_dir, cache, ch, me) = cache_with_channel().await;
    cache
        .enqueue_held(ch, ClientMessageId::new(), body("bye"), me, 100, i64::MAX)
        .await
        .unwrap();
    cache.release_holds(1_000).await.unwrap();
    assert_eq!(cache.next_outbox(1_000).unwrap().len(), 1);
}

#[test]
fn undo_send_is_five_seconds_until_changed() {
    assert_eq!(UndoSend::default(), UndoSend::Seconds5);
    assert_eq!(UndoSend::Off.hold(), None);
    assert_eq!(UndoSend::Seconds5.hold(), Some(Duration::from_secs(5)));
    assert_eq!(UndoSend::Seconds10.hold(), Some(Duration::from_secs(10)));
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn held(secs: u64) -> SendOptions {
    SendOptions {
        hold: Some(Duration::from_secs(secs)),
        ..SendOptions::default()
    }
}

fn bodies(c: &ClientHandle, ch: ChannelId) -> Vec<String> {
    let view = c.open_channel(ch).unwrap();
    let n = view.len();
    view.rows(0..n)
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn undo_removes_it_before_anyone_sees_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let before = std::time::Instant::now();
    let queued = alice
        .send_with(ch, "meant for someone else", Vec::new(), held(30))
        .await
        .unwrap();
    let until = queued.undo_until.expect("held");
    assert!(until > before && until <= std::time::Instant::now() + Duration::from_secs(30));
    let oops = queued.message;
    assert_eq!(
        alice.take_back(ch, oops).await.unwrap(),
        TakeBack::Taken("meant for someone else".into(), None)
    );
    // A later message arrives; the one taken back never does, here or there.
    alice.send_message(ch, "hello").await.unwrap();
    assert!(
        eventually(T, || async {
            bodies(&bob, ch).contains(&"hello".to_string())
        })
        .await
    );
    assert!(!bodies(&bob, ch).contains(&"meant for someone else".to_string()));
    assert!(!bodies(&alice, ch).contains(&"meant for someone else".to_string()));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_message_not_taken_back_goes_out_when_its_hold_ends(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let sent = alice
        .send_with(ch, "on its way", Vec::new(), held(1))
        .await
        .unwrap()
        .message;
    assert!(
        eventually(T, || async {
            bodies(&bob, ch).contains(&"on its way".to_string())
        })
        .await
    );
    assert_eq!(alice.take_back(ch, sent).await.unwrap(), TakeBack::TooLate);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_restart_during_the_hold_sends_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice
        .send_with(ch, "sent before quitting", Vec::new(), held(3600))
        .await
        .unwrap();
    alice.shutdown().await;
    let alice = ClientHandle::restore(env.config(env.origin(), "alice"))
        .await
        .unwrap()
        .expect("restored");
    online(&alice).await;
    assert!(
        eventually(T, || async {
            bodies(&bob, ch).contains(&"sent before quitting".to_string())
        })
        .await
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_goes_at_once_takes_what_was_held_before_it_along(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let first = alice
        .send_with(ch, "see the plan", Vec::new(), held(30))
        .await
        .unwrap()
        .message;
    let asked = alice.send_at_once(ch, "@atlas build it", Vec::new(), held(30));
    assert_eq!(asked.await.unwrap().undo_until, None);
    let both = ["see the plan", "@atlas build it"];
    assert!(
        eventually(T, || async {
            bodies(&bob, ch).ends_with(&both.map(String::from))
        })
        .await
    );
    assert_eq!(alice.take_back(ch, first).await.unwrap(), TakeBack::TooLate);
}

/// Offline nothing goes, so there's nothing to take the Undo away for.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn offline_what_was_held_can_still_be_taken_back(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    env.stop_server().await;
    assert!(
        eventually(T, || async {
            alice.connection() != ConnectionState::Online
        })
        .await
    );
    let plan = alice.send_with(ch, "see the plan", Vec::new(), held(30));
    let first = plan.await.unwrap().message;
    let asked = alice.send_at_once(ch, "@atlas build it", Vec::new(), held(30));
    asked.await.unwrap();
    assert!(alice.is_held(first));
    let taken = alice.take_back(ch, first).await.unwrap();
    assert_eq!(taken, TakeBack::Taken("see the plan".into(), None));
}

/// A reply that's only in a thread waits for nobody in the channel, and nobody there for it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reply_held_in_a_thread_keeps_its_undo(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "the start page").await.unwrap();
    let sent = || {
        let view = alice.open_channel(ch).unwrap();
        let rows = view.rows(0..view.len()).unwrap();
        rows.last().and_then(|row| row.id)
    };
    assert!(eventually(T, || async { sent().is_some() }).await);
    let root = sent();
    let in_thread = |also| SendOptions {
        thread_root: root,
        also_in_channel: also,
        ..held(30)
    };
    let said = |text, also| alice.send_with(ch, text, Vec::new(), in_thread(also));
    let both = said("in both", true).await.unwrap().message;
    let reply = said("only here", false).await.unwrap().message;
    let asked = alice.send_at_once(ch, "@atlas build it", Vec::new(), held(30));
    asked.await.unwrap();
    assert!(alice.is_held(reply) && !alice.is_held(both));
    let next = alice.send_at_once(ch, "go on", Vec::new(), in_thread(false));
    next.await.unwrap();
    assert!(!alice.is_held(reply), "it's in the way there");
}
