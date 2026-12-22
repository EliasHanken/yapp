//! Sending later and silently from the client (#165): a silent message is unread but no
//! mention badge; scheduled messages are listed on all your devices, fetched on
//! connecting, changed and cancelled, and one the server couldn't send is reported once.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually, server_config};
use time::OffsetDateTime;
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState, SendOptions};
use yapp_domain::ChannelId;
use yapp_protocol::scheduled::EditScheduledRequest;
use yapp_server::app::Config;

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn quick() -> Config {
    Config {
        scheduled_every: Duration::from_millis(50),
        ..server_config()
    }
}

fn in_ms(ms: i64) -> OffsetDateTime {
    OffsetDateTime::now_utc() + time::Duration::milliseconds(ms)
}

fn last(c: &ClientHandle, ch: ChannelId) -> Option<MessageView> {
    let v = c.open_channel(ch).ok()?;
    let n = v.len();
    (n > 0).then(|| v.rows(n - 1..n).unwrap().pop()).flatten()
}

fn badge(c: &ClientHandle, ch: ChannelId) -> Option<(u32, u32)> {
    let channel = c
        .workspaces()
        .ok()?
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|x| x.id == ch)?;
    Some((channel.unread, channel.mentions))
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_silent_mention_is_unread_without_a_mention_badge(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let quiet = SendOptions {
        silent: true,
        ..SendOptions::default()
    };
    alice
        .send_with(ch, "@bob whenever you have time", Vec::new(), quiet)
        .await
        .unwrap();
    assert!(eventually(T, || async { badge(&bob, ch) == Some((1, 0)) }).await);
    assert!(last(&bob, ch).unwrap().silent);
    assert!(last(&alice, ch).unwrap().silent, "the sender's copy too");
    alice.send_message(ch, "@bob now, please").await.unwrap();
    assert!(eventually(T, || async { badge(&bob, ch) == Some((2, 1)) }).await);
    assert!(!last(&bob, ch).unwrap().silent);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn scheduled_messages_are_listed_on_every_device_and_go_out_on_time(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;

    let waiting = alice
        .schedule_message(ch, "standup in five", in_ms(60_000), SendOptions::default())
        .await
        .unwrap();
    assert_eq!(alice.scheduled(), std::slice::from_ref(&waiting));
    // Another device of Alice's fetches the list on connecting.
    let laptop = ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
        .await
        .unwrap();
    online(&laptop).await;
    assert!(eventually(T, || async { laptop.scheduled() == [waiting.clone()] }).await);
    assert!(bob.scheduled().is_empty());

    // An edit shows everywhere; then it goes out at its new time.
    let edit = EditScheduledRequest {
        body: Some("standup now".into()),
        send_at: Some(in_ms(500)),
        silent: None,
    };
    let edited = alice.edit_scheduled(waiting.id, edit).await.unwrap();
    assert_eq!(edited.body, "standup now");
    assert!(eventually(T, || async { laptop.scheduled() == [edited.clone()] }).await);
    let arrived = || async { last(&bob, ch).is_some_and(|m| m.body == "standup now") };
    assert!(eventually(T, arrived).await);
    assert!(eventually(T, || async { alice.scheduled().is_empty() }).await);
    assert!(eventually(T, || async { laptop.scheduled().is_empty() }).await);
    // The sender stops with the server, before the test database goes.
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_cancelled_one_never_goes_out(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let waiting = alice
        .schedule_message(ch, "oops", in_ms(400), SendOptions::default())
        .await
        .unwrap();
    alice.cancel_scheduled(waiting.id).await.unwrap();
    assert!(alice.scheduled().is_empty());
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(last(&alice, ch).is_none_or(|m| m.body != "oops"));
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_that_can_no_longer_be_sent_is_reported_once(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let mut events = bob.events();
    let waiting = bob
        .schedule_message(
            env.s.a_general,
            "too late",
            in_ms(400),
            SendOptions::default(),
        )
        .await
        .unwrap();
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(env.s.bob.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
    let failed = tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::ScheduledChanged { newly_failed }) = events.recv().await
                && !newly_failed.is_empty()
            {
                return newly_failed;
            }
        }
    })
    .await
    .expect("told in time");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].id, waiting.id);
    assert!(failed[0].failed.is_some());
    assert_eq!(bob.scheduled().len(), 1, "kept until removed");
    bob.cancel_scheduled(waiting.id).await.unwrap();
    assert!(bob.scheduled().is_empty());
    env.stop_server().await;
}
