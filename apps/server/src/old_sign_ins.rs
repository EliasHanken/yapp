//! Forgetting sign-ins that ended. Each kept the device's name and the exact address it came
//! from, and a used recovery code keeps the address too. [`KEEP_DAYS`] after a sign-in ended
//! (signed out, expired or ended by something else) its row goes; that long after a code was
//! used, its address goes, and the rest of its row stays as the record of its use.
//!
//! Until then an address still has a use: one that signed in within the last
//! [`TRUST_DAYS`] is spared the account's sign-in delay, and someone asking whoever runs the
//! server about a stolen account can be told where from. Nothing else needs these rows: a
//! token whose row is gone is refused like any unknown one.
//!
//! A batch at a time, passing over rows something else holds, so nobody's sign-in waits for
//! it: what it passes over waits for the next time.

use std::time::Duration;

use sqlx::PgPool;

use crate::app::AppState;
use crate::auth::TRUST_DAYS;
use crate::error::AppError;

/// Days a sign-in is kept after it ended, and the address of a recovery code after its use.
pub const KEEP_DAYS: i32 = 30;

// Or an address would stop being trusted before its time.
const _: () = assert!(KEEP_DAYS >= TRUST_DAYS);

/// How often it runs.
const EVERY: Duration = Duration::from_secs(60 * 60);

/// The most rows one statement changes.
pub const BATCH: u32 = 1_000;

/// What one sweep forgot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forgotten {
    pub sign_ins: u64,
    /// Addresses recovery codes were used from.
    pub recovery_addresses: u64,
}

/// Forget everything that's due.
pub async fn sweep(pool: &PgPool) -> Result<Forgotten, AppError> {
    Ok(Forgotten {
        sign_ins: in_batches(
            pool,
            // `least` skips a NULL: when it ended, by being revoked or expiring.
            "WITH old AS MATERIALIZED \
                 (SELECT id FROM sessions \
                  WHERE least(revoked_at, expires_at) <= now() - make_interval(days => $1) \
                  LIMIT $2 FOR UPDATE SKIP LOCKED) \
             DELETE FROM sessions s USING old WHERE s.id = old.id",
        )
        .await?,
        recovery_addresses: in_batches(
            pool,
            "WITH old AS MATERIALIZED \
                 (SELECT id FROM recovery_codes WHERE used_from IS NOT NULL \
                  AND used_at <= now() - make_interval(days => $1) \
                  LIMIT $2 FOR UPDATE SKIP LOCKED) \
             UPDATE recovery_codes c SET used_from = NULL FROM old WHERE c.id = old.id",
        )
        .await?,
    })
}

/// Run `forget`, which takes [`KEEP_DAYS`] and [`BATCH`], until a batch isn't full. How many
/// rows it changed.
async fn in_batches(pool: &PgPool, forget: &'static str) -> Result<u64, AppError> {
    let mut all = 0;
    loop {
        let batch = sqlx::query(forget)
            .bind(KEEP_DAYS)
            .bind(i64::from(BATCH))
            .execute(pool)
            .await?
            .rows_affected();
        all += batch;
        if batch < u64::from(BATCH) {
            return Ok(all);
        }
    }
}

/// [`sweep`] now and then every hour, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state.pool).await {
                Ok(Forgotten {
                    sign_ins: 0,
                    recovery_addresses: 0,
                }) => {}
                Ok(Forgotten {
                    sign_ins,
                    recovery_addresses,
                }) => tracing::info!(sign_ins, recovery_addresses, "forgot old sign-ins"),
                Err(e) => tracing::warn!(error = %e, "forgetting old sign-ins failed"),
            }
        }
    });
}
