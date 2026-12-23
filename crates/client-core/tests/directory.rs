//! A new channel shows up on other members' devices without their connection dropping
//! (`directory.v1`), and its messages arrive live.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelKind, ChannelMedium};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_channel_shows_up_and_talks(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = alice
        .create_channel(env.s.ws_a, "news", ChannelKind::Public, ChannelMedium::Text)
        .await
        .unwrap();
    let listed = || {
        bob.workspaces()
            .unwrap()
            .iter()
            .any(|w| w.channels.iter().any(|c| c.id == ch))
    };
    assert!(
        eventually(T, || async { listed() }).await,
        "bob sees the channel"
    );

    alice.send_message(ch, "first news").await.unwrap();
    let shown = || bob.open_channel(ch).map(|v| v.len()).unwrap_or(0);
    assert!(
        eventually(T, || async { shown() == 1 }).await,
        "and its messages"
    );
}
