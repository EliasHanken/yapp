//! What you picked lately in the composer's lists, kept on this device.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::Env;
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::Cache;
use yapp_client_core::composer::{ActionKey, Recents};
use yapp_domain::UserId;

const KEY: &str = "composer.recent_picks";

/// The picks of `ids`, the last one the newest.
fn picked(ids: &[&str]) -> Recents {
    let mut recents = Recents::default();
    for id in ids {
        recents.note(ActionKey::new("builtin", id));
    }
    recents
}

/// Their keys, newest first.
fn keys(recents: &Recents) -> Vec<String> {
    recents.iter().map(|k| k.as_str().to_owned()).collect()
}

/// What a client reads back when `stored` is what the cache holds.
async fn read_back(stored: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    let cache = Cache::open(&path).unwrap();
    cache.set_pref(KEY, stored).await.unwrap();
    cache.close().await;
    let client = ClientHandle::open_offline(&path, UserId::new())
        .await
        .unwrap();
    let kept = keys(&client.recent_picks());
    client.shutdown().await;
    kept
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn recent_picks_are_there_after_a_restart(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    assert!(keys(&alice.recent_picks()).is_empty());
    alice
        .keep_recent_picks(&picked(&["poll", "send-later"]))
        .unwrap();
    alice.shutdown().await;

    let again = ClientHandle::restore(env.config(env.origin(), "alice"))
        .await
        .unwrap()
        .expect("still signed in");
    assert_eq!(
        keys(&again.recent_picks()),
        ["builtin:send-later", "builtin:poll"],
        "newest first"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn recent_picks_are_gone_after_you_sign_out(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    alice.keep_recent_picks(&picked(&["poll"])).unwrap();
    let kept = support::eventually(std::time::Duration::from_secs(5), || async {
        !keys(&alice.recent_picks()).is_empty()
    });
    assert!(kept.await, "kept while signed in");
    alice.logout().await.unwrap();

    let again = env.client("alice").await;
    assert!(keys(&again.recent_picks()).is_empty());
}

#[tokio::test]
async fn picks_that_cant_be_read_count_as_none() {
    assert!(read_back("not json").await.is_empty());
    assert!(read_back("{\"newer\":1}").await.is_empty());
}

#[tokio::test]
async fn a_longer_list_than_is_remembered_keeps_its_newest() {
    let stored: Vec<String> = (0..Recents::DEFAULT_CAP + 5)
        .map(|n| format!("builtin:{n}"))
        .collect();
    let kept = read_back(&serde_json::to_string(&stored).unwrap()).await;
    assert_eq!(kept, stored[..Recents::DEFAULT_CAP]);
}
