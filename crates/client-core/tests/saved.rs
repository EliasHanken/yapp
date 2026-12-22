//! Saved messages from the client: save, list (from the server), unsave.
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
async fn save_list_unsave(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let key = alice.send_message(ch, "keep this").await.unwrap();
    let id = || alice.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let id = id().unwrap();

    alice.save_message(ch, id, true).await.unwrap();
    let saved = alice.saved().await.unwrap();
    assert_eq!(
        saved.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["keep this"]
    );
    alice.save_message(ch, id, false).await.unwrap();
    assert!(alice.saved().await.unwrap().is_empty());
}
