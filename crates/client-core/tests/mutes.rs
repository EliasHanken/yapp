//! Muting from the client: shown at once, and on your other devices without
//! reconnecting.
#![allow(clippy::unwrap_used, clippy::expect_used)]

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

fn muted(c: &ClientHandle, ch: ChannelId) -> Option<bool> {
    let channels = c.workspaces().unwrap().into_iter().flat_map(|w| w.channels);
    channels
        .map(|c| (c.id, c.muted))
        .chain(c.directs().unwrap().into_iter().map(|d| (d.id, d.muted)))
        .find(|(id, _)| *id == ch)
        .map(|(_, m)| m)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_reaches_your_other_devices(pool: PgPool) {
    let env = Env::new(pool).await;
    let laptop = env.client("bob").await;
    let desktop = ClientHandle::login(env.config(env.origin(), "bob-desktop"), "bob", support::PW)
        .await
        .unwrap();
    online(&laptop).await;
    online(&desktop).await;
    let ch = env.s.a_general;
    laptop.set_muted(ch, true).await.unwrap();
    assert_eq!(muted(&laptop, ch), Some(true), "at once");
    assert!(eventually(T, || async { muted(&desktop, ch) == Some(true) }).await);
    laptop.set_muted(ch, false).await.unwrap();
    assert_eq!(muted(&laptop, ch), Some(false));
    assert!(eventually(T, || async { muted(&desktop, ch) == Some(false) }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn conversations_mute_too(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let dm = bob.open_direct(&[env.s.alice]).await.unwrap();
    bob.set_muted(dm, true).await.unwrap();
    assert_eq!(muted(&bob, dm), Some(true));
}
