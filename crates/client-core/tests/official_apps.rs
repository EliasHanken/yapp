//! YAPP's own bots (`official_apps.v1`) from the app's side: whoever runs a workspace is
//! told what may be added, and a server without them is asked nothing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};

async fn online(c: &ClientHandle) {
    assert!(
        eventually(Duration::from_secs(10), || async {
            c.connection() == ConnectionState::Online
        })
        .await
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_carries_none_offers_none_and_isnt_running_them(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert!(alice.server_has_official_apps());
    let offered = alice.official_apps().await.unwrap();
    assert!(offered.apps.is_empty() && !offered.running);
    alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_whose_operator_wants_none_is_asked_nothing(pool: PgPool) {
    let mut config = support::server_config();
    config.official_bots.on = false;
    let env = Env::with_config(pool, config).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert!(!alice.server_has_official_apps());
    let asked = alice.official_apps().await;
    assert!(
        matches!(asked, Err(ClientError::ServerOutdated)),
        "{asked:?}"
    );
    alice.shutdown().await;
}
