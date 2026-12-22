//! Your mentions across channels, newest first, from what this device holds.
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
async fn mentions_of_you_newest_first(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let general = env.s.a_general;
    let private = alice.open_direct(&[env.s.bob]).await.unwrap();
    let found = || {
        bob.mentions(10)
            .unwrap()
            .into_iter()
            .map(|m| (m.channel_id, m.message.body))
            .collect::<Vec<_>>()
    };
    for text in ["hey @bob", "@bobby isn't you", "no mention"] {
        alice.send_message(general, text).await.unwrap();
    }
    // Sending only queues a message, and each channel's queue goes out on its own: wait
    // until the server has the first mention before sending the next, so "newest"
    // follows the order they're sent in.
    assert!(eventually(T, || async { found().len() == 1 }).await);
    alice.send_message(private, "@Bob, look").await.unwrap();
    bob.send_message(general, "talking to myself @bob")
        .await
        .unwrap();

    let want = vec![
        (private, "@Bob, look".to_owned()),
        (general, "hey @bob".to_owned()),
    ];
    assert!(
        eventually(T, || async { found() == want }).await,
        "{:?}",
        found()
    );
    assert_eq!(bob.mentions(1).unwrap().len(), 1, "at most the limit");
    assert!(alice.mentions(10).unwrap().is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn blocked_people_dont_crowd_out_the_rest(pool: PgPool) {
    let env = Env::new(pool).await;
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(env.s.ws_a.as_uuid())
        .bind(env.s.carol.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
    let (alice, bob, carol) = (
        env.client("alice").await,
        env.client("bob").await,
        env.client("carol").await,
    );
    for c in [&alice, &bob, &carol] {
        online(c).await;
    }
    let ch = env.s.a_general;
    carol.send_message(ch, "older @bob").await.unwrap();
    assert!(eventually(T, || async { bob.mentions(10).unwrap().len() == 1 }).await);
    // More mentions from alice than the limit leaves room for, then bob blocks her.
    for i in 0..30 {
        alice.send_message(ch, &format!("@bob {i}")).await.unwrap();
    }
    assert!(eventually(T, || async { bob.mentions(100).unwrap().len() == 31 }).await);
    bob.block(env.s.alice).await.unwrap();

    let found: Vec<String> = bob
        .mentions(1)
        .unwrap()
        .into_iter()
        .map(|m| m.message.body)
        .collect();
    assert_eq!(found, ["older @bob"]);
}
