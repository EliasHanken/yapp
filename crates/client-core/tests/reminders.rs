//! Remind me from the client (`reminders.v1`, beta slice 9): a reminder set on one
//! device is listed on all of yours, comes due once at its time (told once per device,
//! never again on a later read of the list or a restart), and clearing it on one device
//! clears it everywhere, so the others can take their notification away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually, server_config};
use time::OffsetDateTime;
use tokio::sync::broadcast::Receiver;
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::MessageId;
use yapp_server::app::Config;

const T: Duration = Duration::from_secs(10);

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

/// What `events` told of reminders until it was quiet for a while: the messages told
/// as newly due, and those told as cleared.
async fn told(events: &mut Receiver<ClientEvent>) -> (Vec<MessageId>, Vec<MessageId>) {
    let (mut due, mut cleared) = (Vec::new(), Vec::new());
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(700), events.recv()).await {
        if let ClientEvent::RemindersChanged {
            newly_due,
            cleared: gone,
        } = ev
        {
            due.extend(newly_due.iter().map(|r| r.message.id));
            cleared.extend(gone);
        }
    }
    (due, cleared)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reminder_fires_once_on_one_device_and_clears_everywhere(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let desk = env.client("alice").await;
    let laptop = ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
        .await
        .unwrap();
    let bob = env.client("bob").await;
    for c in [&desk, &laptop, &bob] {
        online(c).await;
    }
    assert!(desk.server_has_reminders());
    let ch = env.s.a_general;
    let key = bob.send_message(ch, "the deploy plan").await.unwrap();
    let sent = || bob.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { sent().is_some() }).await);
    let message = sent().unwrap();

    let (mut on_desk, mut on_laptop) = (desk.events(), laptop.events());
    let set = desk
        .remind_me(ch, message, in_ms(800), false)
        .await
        .unwrap();
    assert_eq!(desk.reminder_on(message), Some(set.clone()));
    assert!(eventually(T, || async { laptop.reminder_on(message).is_some() }).await);
    assert!(bob.reminders().is_empty());

    // It comes due once, and each device is told once.
    let due_on = |c: &ClientHandle| {
        c.reminder_on(message)
            .is_some_and(|r| r.due_since.is_some())
    };
    assert!(eventually(T, || async { due_on(&desk) && due_on(&laptop) }).await);
    assert_eq!(told(&mut on_desk).await.0, [message]);
    assert_eq!(told(&mut on_laptop).await.0, [message]);
    // Another change to the list doesn't tell of it again.
    let other = bob.send_message(ch, "lunch?").await.unwrap();
    let other = || bob.sent_message(other).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { other().is_some() }).await);
    laptop
        .remind_me(ch, other().unwrap(), in_ms(60_000), false)
        .await
        .unwrap();
    assert!(told(&mut on_desk).await.0.is_empty(), "not told again");

    // Cleared on the laptop: gone from the desk too, which is told so.
    laptop.clear_reminder(ch, message).await.unwrap();
    assert!(eventually(T, || async { desk.reminder_on(message).is_none() }).await);
    assert!(told(&mut on_desk).await.1.contains(&message));
    assert_eq!(desk.reminders().len(), 1, "the other one still waits");
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reminder_that_came_due_while_the_app_was_closed_is_told_once(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = bob.send_message(ch, "standup notes").await.unwrap();
    let sent = || bob.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { sent().is_some() }).await);
    let message = sent().unwrap();
    bob.remind_me(ch, message, in_ms(400), false).await.unwrap();
    let config = env.config(env.origin(), "bob-laptop");
    drop(bob);
    tokio::time::sleep(Duration::from_millis(900)).await;

    // The laptop opens after it came due: told of it once...
    let laptop = ClientHandle::login(config.clone(), "bob", PW, None)
        .await
        .unwrap();
    let mut events = laptop.events();
    online(&laptop).await;
    let (due, _) = told(&mut events).await;
    assert_eq!(due, [message]);
    // ...and not again when it starts again with the same cache.
    laptop.shutdown().await;
    let again = ClientHandle::login(config, "bob", PW, None).await.unwrap();
    let mut events = again.events();
    online(&again).await;
    assert!(eventually(T, || async { again.reminder_on(message).is_some() }).await);
    assert!(told(&mut events).await.0.is_empty());
    env.stop_server().await;
}
