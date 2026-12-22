use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use yapp_domain::ChannelId;

use crate::error::AppError;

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

/// Hold `channel`'s row until the transaction ends; false if there's no such channel.
///
/// A temporary room's row goes with everything in it, so what changes something in a
/// channel takes the channel first and the rest after: taken the other way round, it and
/// an ending room would wait for each other. Only its workspace comes before it, which an
/// audit entry holds: whoever changes the workspace takes that first, then its channels.
///
/// To change a workspace, or do one thing at a time in it, take it `FOR NO KEY UPDATE`,
/// never `FOR UPDATE`. That keeps out others who do and joins (`FOR SHARE`), but not what's
/// only written down under it, as a post does while it holds its channel (an audit entry,
/// an event for apps): that would wait for the workspace as the workspace's holder waits for
/// the channel.
pub(crate) async fn lock_channel(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<bool, sqlx::Error> {
    sqlx::query(
        "SELECT 1 FROM workspaces WHERE id = (SELECT workspace_id FROM channels WHERE id = $1) \
         FOR KEY SHARE",
    )
    .bind(channel.as_uuid())
    .execute(&mut *conn)
    .await?;
    let there: Option<i32> = sqlx::query_scalar("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(channel.as_uuid())
        .fetch_optional(conn)
        .await?;
    Ok(there.is_some())
}

/// Commit `tx`, then do `after`: all of it once it's begun, even if whoever asked hangs up
/// or runs out of time meanwhile.
pub(crate) async fn commit_then(
    tx: Transaction<'static, Postgres>,
    after: impl Future<Output = ()> + Send + 'static,
) -> Result<(), AppError> {
    let both = tokio::spawn(async move {
        tx.commit().await?;
        after.await;
        Ok(())
    });
    both.await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("what follows a commit: {e}")))?
}

/// The answer to `err`, met storing something about a channel or a message: `NotFound`
/// when that's gone, as when a temporary room ended meanwhile.
pub(crate) fn not_found_if_gone(err: sqlx::Error) -> AppError {
    let gone = (err.as_database_error()).is_some_and(|d| d.is_foreign_key_violation());
    match gone {
        true => AppError::NotFound,
        false => err.into(),
    }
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
