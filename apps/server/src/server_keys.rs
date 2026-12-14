//! Secret keys the server makes for itself, one per purpose, created on first use and
//! kept in the database so they survive restarts and are shared by every process.

use sqlx::PgPool;

/// The key for `purpose`, made now if there's none yet.
pub async fn key(pool: &PgPool, purpose: &str) -> anyhow::Result<[u8; 32]> {
    let mut fresh = [0u8; 32];
    getrandom::fill(&mut fresh).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
    // Two processes asking at once both insert; one wins and both read the winner.
    sqlx::query("INSERT INTO server_keys (purpose, key) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(purpose)
        .bind(&fresh[..])
        .execute(pool)
        .await?;
    let stored: Vec<u8> = sqlx::query_scalar("SELECT key FROM server_keys WHERE purpose = $1")
        .bind(purpose)
        .fetch_one(pool)
        .await?;
    stored
        .try_into()
        .map_err(|_| anyhow::anyhow!("the server key for {purpose} is not 32 bytes"))
}
