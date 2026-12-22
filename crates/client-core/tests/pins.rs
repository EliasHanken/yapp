//! Pinned messages from the client: pin, list (from the server), unpin.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn pin_list_unpin(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = bob.send_message(ch, "the rules").await.unwrap();
    let id = || bob.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let id = id().unwrap();

    assert!(
        bob.pin_message(ch, id, true).await.is_err(),
        "members don't pin"
    );
    alice.pin_message(ch, id, true).await.unwrap();
    let pinned = bob.pins(ch).await.unwrap();
    assert_eq!(
        pinned.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["the rules"]
    );
    alice.pin_message(ch, id, false).await.unwrap();
    assert!(bob.pins(ch).await.unwrap().is_empty());
}
