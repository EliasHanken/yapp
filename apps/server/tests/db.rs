use std::time::Duration;

use serde::de::{Deserialize, Deserializer, Error, Visitor};
use sqlx::PgPool;
use uuid::Uuid;
use yapp_protocol::http::AuditAction;
use yapp_server::app::{AppState, spawn};
use yapp_server::db::{MIGRATOR, pending_migrations};
use yapp_server::testing::{empty_database, server_pool};

#[sqlx::test(migrations = false)]
async fn a_database_behind_the_code_lists_what_it_is_missing(pool: PgPool) {
    empty_database(&pool).await.unwrap();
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

/// Takes the names of an enum's values from its `Deserialize`: all there are, with no list here
/// that somebody could forget to add to.
struct NamesOf<'a>(&'a mut &'static [&'static str]);

impl<'de> Deserializer<'de> for NamesOf<'_> {
    type Error = serde::de::value::Error;

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        names: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Self::Error> {
        *self.0 = names;
        Err(Self::Error::custom("only its names are wanted"))
    }

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(Self::Error::custom("not an enum"))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option
        unit unit_struct newtype_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

async fn a_workspace(pool: &PgPool) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, 'W')")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

/// Whether the audit log of `workspace` takes an entry of `action`.
async fn logs(pool: &PgPool, workspace: Uuid, action: &str) -> bool {
    sqlx::query("INSERT INTO audit_log (workspace_id, action) VALUES ($1, $2)")
        .bind(workspace)
        .bind(action)
        .execute(pool)
        .await
        .is_ok()
}

/// Each migration that adds an action writes the list anew, and could leave out what another
/// added.
#[sqlx::test(migrations = "./migrations")]
async fn the_audit_log_takes_every_action_there_is(pool: PgPool) {
    let mut actions: &[&str] = &[];
    assert!(AuditAction::deserialize(NamesOf(&mut actions)).is_err());
    assert!(actions.len() > 50, "{actions:?}");
    let workspace = a_workspace(&pool).await;
    let mut refused = Vec::new();
    // `unknown` is what an app makes of one that it doesn't know: the server writes none.
    for action in actions.iter().filter(|action| **action != "unknown") {
        if !logs(&pool, workspace, action).await {
            refused.push(action);
        }
    }
    assert!(refused.is_empty(), "the database refuses {refused:?}");
}

/// Whatever the migrations before it put on the list: some of them were written later.
#[sqlx::test(migrations = false)]
async fn bringing_asks_takes_no_action_out_of_the_audit_log(pool: PgPool) {
    empty_database(&pool).await.unwrap();
    let ours = MIGRATOR.iter().find(|m| m.description == "asks");
    let ours = ours.expect("the migration that brings asks");
    for m in MIGRATOR.iter().filter(|m| m.version < ours.version) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql(
        "ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check, \
         ADD CONSTRAINT audit_log_action_check \
         CHECK (action IN ('invite_created', 'from_a_neighbour'))",
    )
    .execute(&pool)
    .await
    .unwrap();
    let workspace = a_workspace(&pool).await;
    assert!(logs(&pool, workspace, "from_a_neighbour").await);
    let brought = sqlx::raw_sql(ours.sql.clone()).execute(&pool).await;
    brought.expect("what's in the log already may stay");
    for action in ["invite_created", "from_a_neighbour", "ask_answered"] {
        assert!(logs(&pool, workspace, action).await, "{action}");
    }
    assert!(!logs(&pool, workspace, "nonsense").await);
}
