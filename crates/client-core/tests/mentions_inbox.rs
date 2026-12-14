//! Your mentions across channels, newest first, from what this device holds.
#![allow(clippy::unwrap_used, clippy::expect_used)]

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
    for (ch, text) in [
        (general, "hey @bob"),
        (general, "@bobby isn't you"),
        (general, "no mention"),
        (private, "@Bob, look"),
    ] {
        alice.send_message(ch, text).await.unwrap();
    }
    bob.send_message(general, "talking to myself @bob")
        .await
        .unwrap();

    let found = || {
        bob.mentions(10)
            .unwrap()
            .into_iter()
            .map(|m| (m.channel_id, m.message.body))
            .collect::<Vec<_>>()
    };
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
