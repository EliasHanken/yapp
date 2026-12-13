//! Presence from the client (M1 slice 7b): see colleagues come and go, choose a status.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::ClientEvent;
use yapp_domain::{Presence, Status};

const T: Duration = Duration::from_secs(5);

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
