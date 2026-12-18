//! Undo Send (beta slice 9): text you send waits in the outbox for a few seconds, during
//! which you can take it back; nobody else ever sees a message taken back. The hold is
//! this device's only: quitting during it sends the message when the app starts again.
#![allow(clippy::unwrap_used, clippy::expect_used)]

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

const T: Duration = Duration::from_secs(10);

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
                }],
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
async fn once_its_hold_is_over_it_cant_be_taken_back() {
    let (_dir, cache, ch, me) = cache_with_channel().await;
    let held = ClientMessageId::new();
    cache
        .enqueue_held(ch, held, body("too late"), me.clone(), 100, 200)
        .await
        .unwrap();
    assert!(cache.take_back(held).await.unwrap().is_none());
    assert_eq!(cache.next_outbox(200).unwrap().len(), 1, "still going out");
    // Nor one that was never held.
    let plain = ClientMessageId::new();
    cache
        .enqueue_send(ch, plain, body("plain"), me, 300)
        .await
        .unwrap();
    assert!(cache.take_back(plain).await.unwrap().is_none());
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
    let oops = alice
        .send_with(ch, "meant for someone else", Vec::new(), held(30))
        .await
        .unwrap();
    assert_eq!(
        alice.take_back(oops).await.unwrap(),
        TakeBack::Taken("meant for someone else".into())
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
        .unwrap();
    assert!(
        eventually(T, || async {
            bodies(&bob, ch).contains(&"on its way".to_string())
        })
        .await
    );
    assert_eq!(alice.take_back(sent).await.unwrap(), TakeBack::TooLate);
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
