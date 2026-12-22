use std::time::Duration;

use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;

/// Embedded, forward-only schema migrations.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Connect a bounded pool.
pub async fn connect(url: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url)
        .await
}

/// Versions of the embedded migrations this database has not applied yet, in order.
pub async fn pending_migrations(pool: &PgPool) -> Result<Vec<i64>, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(pool)
        .await?;
    let applied: Vec<i64> = if exists {
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success")
            .fetch_all(pool)
            .await?
    } else {
        Vec::new()
    };
    Ok(MIGRATOR
        .iter()
        .map(|m| m.version)
        .filter(|v| !applied.contains(v))
        .collect())
}

/// True if the error is a unique-constraint violation.
pub(crate) fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .is_some_and(|d| d.is_unique_violation())
}

#[cfg(test)]
mod tests {
    use sqlx::{ConnectOptions, Connection, postgres::PgConnectOptions};

    use super::MIGRATOR;

    /// Not a test: applies the migrations to `template1`, which Postgres copies for every
    /// new database, so that each test's starts out migrated and `#[sqlx::test]` only
    /// checks that it is. CI runs this before the tests, on a Postgres of its own; run by
    /// hand it would change every database made on that Postgres afterwards.
    #[tokio::test]
    #[ignore = "changes the Postgres server's template1; CI runs it by name"]
    #[allow(clippy::unwrap_used)]
    async fn new_databases_start_out_migrated() {
        let url = std::env::var("DATABASE_URL").unwrap();
        let options: PgConnectOptions = url.parse().unwrap();
        let mut template = options.database("template1").connect().await.unwrap();
        MIGRATOR.run(&mut template).await.unwrap();
        template.close().await.unwrap();
    }
}
