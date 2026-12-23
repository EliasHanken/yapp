//! A channel's latest files and links from the client: read from its messages, without
//! those of people you've blocked.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::files_and_links::Brought;
use yapp_client_core::{ClientHandle, ConnectionState};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn links_are_listed_where_they_last_were(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_lists_files_and_links());
    let ch = env.s.a_general;
    let mut last = None;
    for text in [
        "https://a.example",
        "just talk",
        "https://b.example again https://a.example",
    ] {
        let key = bob.send_message(ch, text).await.unwrap();
        let id = || bob.sent_message(key).unwrap().and_then(|m| m.id);
        assert!(eventually(T, || async { id().is_some() }).await);
        last = id();
    }
    let finds = alice.files_and_links(ch).await.unwrap();
    let hosts: Vec<_> = finds
        .iter()
        .map(|f| match &f.what {
            Brought::Link(to) => to.host.as_str(),
            Brought::File(name) => name,
        })
        .collect();
    assert_eq!(hosts, ["b.example", "a.example"]);
    assert!(finds.iter().all(|f| Some(f.message) == last));

    alice.block(env.s.bob).await.unwrap();
    assert!(alice.files_and_links(ch).await.unwrap().is_empty());
}
