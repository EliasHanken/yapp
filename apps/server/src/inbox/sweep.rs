//! Tidying inboxes, once a day: open items past [`OPEN_DAYS`] and the oldest beyond
//! [`MAX_OPEN`] a person are finished for them, and finished ones past [`DONE_DAYS`] are
//! forgotten. The messages stay where they are.
//!
//! A batch at a time, passing over items something else holds, so nobody's message or
//! Done waits for it: what it passes over waits for the next day.

use std::collections::BTreeSet;
use std::time::Duration;

use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::UserId;

use super::{DONE_DAYS, MAX_OPEN, OPEN_DAYS, announce};
use crate::app::AppState;
use crate::error::AppError;

/// How often it runs.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The most rows one statement changes.
const BATCH: i64 = 1_000;

/// Tidy every inbox, and tell the devices of those whose list changed.
pub async fn sweep(state: &AppState) -> Result<(), AppError> {
    let mut owners = finish_old(&state.pool).await?;
    owners.extend(finish_beyond_the_most(&state.pool).await?);
    let owners: Vec<UserId> = owners.into_iter().map(UserId::from_uuid).collect();
    announce(state, &owners);
    forget_finished(&state.pool).await
}

/// Finish what needed someone for [`OPEN_DAYS`]; whose.
async fn finish_old(pool: &PgPool) -> Result<BTreeSet<Uuid>, AppError> {
    let mut owners = BTreeSet::new();
    loop {
        let batch: Vec<Uuid> = sqlx::query_scalar(
            "WITH old AS MATERIALIZED \
                 (SELECT user_id, message_id FROM inbox_items WHERE done_at IS NULL \
                  AND since < now() - make_interval(days => $1) \
                  LIMIT $2 FOR UPDATE SKIP LOCKED) \
             UPDATE inbox_items i SET done_at = now() FROM old \
             WHERE i.user_id = old.user_id AND i.message_id = old.message_id \
             RETURNING i.user_id",
        )
        .bind(OPEN_DAYS)
        .bind(BATCH)
        .fetch_all(pool)
        .await?;
        let last = (batch.len() as i64) < BATCH;
        owners.extend(batch);
        if last {
            return Ok(owners);
        }
    }
}

/// Finish the oldest of whoever has more than [`MAX_OPEN`] open; whose.
async fn finish_beyond_the_most(pool: &PgPool) -> Result<Vec<Uuid>, AppError> {
    let crowded: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM inbox_items WHERE done_at IS NULL \
         GROUP BY user_id HAVING count(*) > $1",
    )
    .bind(MAX_OPEN)
    .fetch_all(pool)
    .await?;
    for owner in &crowded {
        sqlx::query(
            "WITH beyond AS MATERIALIZED \
                 (SELECT message_id FROM inbox_items WHERE user_id = $1 AND done_at IS NULL \
                  ORDER BY since DESC, message_id DESC OFFSET $2), \
             free AS MATERIALIZED \
                 (SELECT i.message_id FROM inbox_items i JOIN beyond b USING (message_id) \
                  WHERE i.user_id = $1 AND i.done_at IS NULL FOR UPDATE OF i SKIP LOCKED) \
             UPDATE inbox_items i SET done_at = now() FROM free \
             WHERE i.user_id = $1 AND i.message_id = free.message_id",
        )
        .bind(owner)
        .bind(MAX_OPEN)
        .execute(pool)
        .await?;
    }
    Ok(crowded)
}

/// Delete what was finished [`DONE_DAYS`] ago.
async fn forget_finished(pool: &PgPool) -> Result<(), AppError> {
    loop {
        let deleted = sqlx::query(
            "WITH old AS MATERIALIZED \
                 (SELECT user_id, message_id FROM inbox_items \
                  WHERE done_at < now() - make_interval(days => $1) \
                  LIMIT $2 FOR UPDATE SKIP LOCKED) \
             DELETE FROM inbox_items i USING old \
             WHERE i.user_id = old.user_id AND i.message_id = old.message_id",
        )
        .bind(DONE_DAYS)
        .bind(BATCH)
        .execute(pool)
        .await?
        .rows_affected();
        if deleted < BATCH as u64 {
            return Ok(());
        }
    }
}

/// [`sweep`] now and then every day, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = sweep(&state).await {
                tracing::warn!(error = %e, "tidying inboxes failed");
            }
        }
    });
}
