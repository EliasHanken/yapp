//! Presence from the client (M1 slice 7b): see colleagues come and go, choose a status.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientEvent, ConnectionState};
use yapp_domain::{Presence, Status};

const T: Duration = Duration::from_secs(5);

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_own_status_is_shown_like_anyone_elses(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let me = alice.user_id();
    assert!(
        eventually(T, || async {
            alice.connection() == ConnectionState::Online
        })
        .await
    );
    assert_eq!(
        alice.status_of(me),
        Status::Online,
        "in member lists, as yourself"
    );
    alice.set_presence(Presence::DoNotDisturb).await.unwrap();
    assert_eq!(
        alice.status_of(me),
        Status::DoNotDisturb,
        "your choice, at once"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn colleagues_see_your_status_and_when_you_leave(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let (a, b) = (alice.user_id(), bob.user_id());
    let mut events = bob.events();
    assert!(eventually(T, || async { bob.status_of(a) == Status::Online }).await);
    assert!(eventually(T, || async { alice.status_of(b) == Status::Online }).await);
    assert_eq!(alice.my_presence(), Presence::Online);

    alice.set_presence(Presence::DoNotDisturb).await.unwrap();
    assert_eq!(
        alice.my_presence(),
        Presence::DoNotDisturb,
        "yours, at once"
    );
    assert!(eventually(T, || async { bob.status_of(a) == Status::DoNotDisturb }).await);
    let mut told = false;
    while let Ok(event) = events.try_recv() {
        told |= matches!(event, ClientEvent::PresenceChanged);
    }
    assert!(told, "bob's app is told to redraw");

    alice.shutdown().await;
    assert!(eventually(T, || async { bob.status_of(a) == Status::Offline }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn leaving_your_device_alone_shows_idle_even_after_reconnecting(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let a = alice.user_id();
    assert!(eventually(T, || async { bob.status_of(a) == Status::Online }).await);
    let alice_online = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(T, alice_online).await);

    alice.set_idle(true).await.unwrap();
    assert_eq!(alice.my_status(), Status::Idle, "yours, at once");
    assert!(eventually(T, || async { bob.status_of(a) == Status::Idle }).await);

    env.stop_server().await;
    let offline = || async {
        alice.connection() != ConnectionState::Online && bob.connection() != ConnectionState::Online
    };
    assert!(eventually(T, offline).await, "both notice");
    env.start_server().await;
    let online = || async {
        alice.connection() == ConnectionState::Online && bob.connection() == ConnectionState::Online
    };
    assert!(eventually(T, online).await, "both are back");
    assert!(
        eventually(T, || async { bob.status_of(a) == Status::Idle }).await,
        "still idle once both are back"
    );

    alice.set_idle(false).await.unwrap();
    assert_eq!(alice.my_status(), Status::Online);
    assert!(eventually(T, || async { bob.status_of(a) == Status::Online }).await);
    alice.set_presence(Presence::DoNotDisturb).await.unwrap();
    alice.set_idle(true).await.unwrap();
    assert_eq!(alice.my_status(), Status::DoNotDisturb, "a choice wins");
}
