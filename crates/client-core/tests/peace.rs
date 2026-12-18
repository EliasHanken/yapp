//! Keeping the peace from the client (beta slice 5b): what slow mode, a time-out and a
//! lockdown look like to the people under them, as the server says.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::DeliveryState;
use yapp_client_core::{ClientHandle, ConnectionState};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_timed_out_message_is_not_retried(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let (ws, ch) = (env.s.ws_a, env.s.a_general);

    alice
        .time_out(ws, env.s.bob, 60, "cool down")
        .await
        .unwrap();
    assert!(
        eventually(T, || async { bob.timed_out_until(ws).is_some() }).await,
        "bob hears of it live"
    );
    assert!(bob.timed_out_in(ch).is_some());
    let key = bob.send_message(ch, "let me in").await.unwrap();
    let failed = || {
        matches!(
            bob.sent_message(key).unwrap().map(|m| m.state),
            Some(DeliveryState::Failed { .. })
        )
    };
    assert!(
        eventually(T, || async { failed() }).await,
        "failed for good"
    );
    // Not retried behind the scenes.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(failed());

    alice.lift_timeout(ws, env.s.bob).await.unwrap();
    assert!(eventually(T, || async { bob.timed_out_until(ws).is_none() }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn slow_mode_waits_after_a_post_and_spares_who_set_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;

    alice.set_slow_mode(ch, 10).await.unwrap();
    assert!(eventually(T, || async { bob.slow_mode(ch) == 10 }).await);
    assert_eq!(
        alice.slow_mode(ch),
        0,
        "the owner may set it, so isn't slowed"
    );
    assert_eq!(bob.slow_mode_wait(ch), None);
    let key = bob.send_message(ch, "one").await.unwrap();
    let sent = || {
        bob.sent_message(key)
            .unwrap()
            .is_some_and(|m| m.state == DeliveryState::Sent)
    };
    assert!(eventually(T, || async { sent() }).await);
    let wait = bob.slow_mode_wait(ch).expect("waiting");
    assert!(
        wait <= Duration::from_secs(10) && wait > Duration::from_secs(5),
        "{wait:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_lockdown_reaches_everyone_and_lifts(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let (ws, ch) = (env.s.ws_a, env.s.a_general);

    alice.start_lockdown(ws, "raid").await.unwrap();
    assert!(
        eventually(T, || async { bob.lockdown(ws).is_some() }).await,
        "live"
    );
    assert_eq!(bob.lockdown(ws).unwrap().reason, "raid");
    assert_eq!(bob.slow_mode(ch), 30, "every channel slowed");
    assert!(alice.lockdown(ws).is_some());

    alice.lift_lockdown(ws).await.unwrap();
    assert!(eventually(T, || async { bob.lockdown(ws).is_none() }).await);
    assert_eq!(bob.slow_mode(ch), 0);
}
