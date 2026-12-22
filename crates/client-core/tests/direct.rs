//! Direct messages from the client (M1 slice 4b).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ConnectionState};

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_dm_appears_for_both_and_carries_messages_live(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    let online = |c: &yapp_client_core::ClientHandle| c.connection() == ConnectionState::Online;
    assert!(
        eventually(Duration::from_secs(5), || async {
            online(&bob) && online(&alice)
        })
        .await
    );

    let people = alice.people().await.unwrap();
    assert_eq!(
        people
            .iter()
            .map(|p| p.username.as_str())
            .collect::<Vec<_>>(),
        ["bob"]
    );

    let dm = alice.open_direct(&[env.s.bob]).await.unwrap();
    let mine = alice.directs().unwrap();
    assert_eq!(mine.len(), 1);
    let names: Vec<_> = mine[0].others.iter().map(|u| u.username.as_str()).collect();
    assert_eq!(names, ["bob"], "named by the other people, not me");
    assert!(
        eventually(Duration::from_secs(5), || async {
            bob.directs().unwrap().iter().any(|d| d.id == dm)
        })
        .await,
        "bob's client learns about it live"
    );

    alice.send_message(dm, "psst").await.unwrap();
    let bob_got = || async {
        let Ok(v) = bob.open_channel(dm) else {
            return false;
        };
        v.rows(0..v.len()).unwrap().iter().any(|m| m.body == "psst")
    };
    assert!(eventually(Duration::from_secs(5), bob_got).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn strangers_cannot_be_messaged(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    assert!(matches!(
        alice.open_direct(&[env.s.carol]).await,
        Err(ClientError::NotFound)
    ));
}
