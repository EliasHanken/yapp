//! Channel names and topics from the client: an admin changes them and other members'
//! devices show it without reconnecting.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::ChannelId;

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn topic(c: &ClientHandle, ch: ChannelId) -> Option<String> {
    c.workspaces()
        .unwrap()
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|c| c.id == ch)
        .map(|c| c.topic)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_topic_reaches_other_members(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.set_topic(ch, "Release on Friday").await.unwrap();
    assert_eq!(
        topic(&alice, ch).as_deref(),
        Some("Release on Friday"),
        "at once"
    );
    let shown = || topic(&bob, ch).as_deref() == Some("Release on Friday");
    assert!(eventually(T, || async { shown() }).await);
    assert!(bob.set_topic(ch, "mine").await.is_err(), "members don't");
}

fn name(c: &ClientHandle, ch: ChannelId) -> Option<String> {
    c.workspaces()
        .unwrap()
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|c| c.id == ch)
        .map(|c| c.name)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_name_reaches_other_members(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.rename_channel(ch, "town-square").await.unwrap();
    assert_eq!(name(&alice, ch).as_deref(), Some("town-square"), "at once");
    assert!(
        eventually(T, || async {
            name(&bob, ch).as_deref() == Some("town-square")
        })
        .await
    );
    assert!(alice.rename_channel(ch, "private").await.is_err(), "taken");
}
