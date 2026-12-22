//! Typing indicators from the client: tell the server, see others typing, and see it
//! end when their message arrives.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_typing_shows_until_their_message_arrives(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let mut events = bob.events();

    alice.typing(ch).await.unwrap();
    assert!(eventually(T, || async { bob.typing_in(ch) == [env.s.alice] }).await);
    assert!(alice.typing_in(ch).is_empty(), "never yourself");
    let told = tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::TypingChanged { channel_id }) = events.recv().await {
                return channel_id;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(told, ch);

    alice.send_message(ch, "done").await.unwrap();
    assert!(eventually(T, || async { bob.typing_in(ch).is_empty() }).await);
}
