//! Saved messages from the client: save, list (from the server), unsave. It shows on the
//! click, and goes back if the server says no (#840).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::MessageId;

const T: Duration = support::PATIENCE;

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

    let saves = alice.save_message(ch, id, true);
    assert!(alice.is_saved(id), "on the click");
    saves.await.unwrap();
    assert!(alice.is_saved(id));
    let saved = alice.saved().await.unwrap();
    assert_eq!(
        saved.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["keep this"]
    );
    alice.save_message(ch, id, false).await.unwrap();
    assert!(!alice.is_saved(id));
    assert!(alice.saved().await.unwrap().is_empty());

    let gone = MessageId::new();
    let saves = alice.save_message(ch, gone, true);
    assert!(alice.is_saved(gone), "on the click");
    saves.await.unwrap_err();
    assert!(!alice.is_saved(gone), "there's no such message");
}
