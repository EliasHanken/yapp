//! Not a test, but what CI runs before them: every new database starts out migrated.
#![allow(clippy::unwrap_used)]

use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, Connection};
use yapp_server::db::MIGRATOR;

/// Applies the migrations to `template1`, which Postgres copies for every new database, so
/// that each test's starts out migrated and `#[sqlx::test]` only checks that it is. For a
/// Postgres of CI's own: run by hand it would change every database made there afterwards.
///
/// A program of its own, so that a job that runs a part of the tests builds this and not
/// every library's unit tests.
#[tokio::test]
#[ignore = "changes the Postgres server's template1; CI runs it by name"]
async fn new_databases_start_out_migrated() {
    let url = std::env::var("DATABASE_URL").unwrap();
    let options: PgConnectOptions = url.parse().unwrap();
    let mut template = options.database("template1").connect().await.unwrap();
    MIGRATOR.run(&mut template).await.unwrap();
    template.close().await.unwrap();
}
