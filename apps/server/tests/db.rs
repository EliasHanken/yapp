use std::time::Duration;

use sqlx::PgPool;
use yapp_server::app::{AppState, spawn};
use yapp_server::db::{MIGRATOR, pending_migrations};
use yapp_server::testing::server_pool;

#[sqlx::test(migrations = false)]
async fn a_database_behind_the_code_lists_what_it_is_missing(pool: PgPool) {
    // Empty even where new databases start out migrated (src/db.rs).
    sqlx::raw_sql("DROP SCHEMA public CASCADE; CREATE SCHEMA public")
        .execute(&pool)
        .await
        .unwrap();
    let all: Vec<i64> = MIGRATOR.iter().map(|m| m.version).collect();
    assert_eq!(
        pending_migrations(&pool).await.unwrap(),
        all,
        "a new database"
    );
    MIGRATOR.run(&pool).await.unwrap();
    assert!(pending_migrations(&pool).await.unwrap().is_empty());
}

/// Wait until `check` holds, for 10 s at most.
async fn eventually(what: &str, check: impl Fn() -> bool) {
    let held = async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), held)
        .await
        .unwrap_or_else(|_| panic!("after 10 s, not yet: {what}"));
}

/// A server under test runs on a pool of its own (`testing::server_pool`): what it opens
/// comes out of none of the 20 connections that sqlx's pools for tests share.
#[sqlx::test(migrations = "./migrations")]
async fn a_server_under_test_takes_nothing_from_the_tests_pool(pool: PgPool) {
    let own = server_pool(&pool);
    let srv = spawn(AppState::new(own.clone()), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    // Its periodic jobs each make a first pass as it starts, several at a time.
    eventually("the server opened connections", || own.size() >= 2).await;
    assert!(
        pool.size() <= 1,
        "the test's pool has {} connections: more than the one its migrations ran on",
        pool.size()
    );
    srv.shutdown().await.unwrap();
}

/// A server's pool closes with the test's, which the harness closes before it deletes
/// the test's database: Postgres deletes none that still has connections.
#[sqlx::test(migrations = false)]
async fn a_servers_pool_closes_with_the_tests_pool(pool: PgPool) {
    let own = server_pool(&pool);
    sqlx::query("SELECT 1").execute(&own).await.unwrap();
    assert_eq!(own.size(), 1);

    pool.close().await;
    eventually("the server's pool closed", || own.is_closed()).await;
    eventually("its connections are gone", || own.size() == 0).await;
}
