//! Tidying inboxes, once a day: open items past [`OPEN_DAYS`] and the oldest beyond
//! [`MAX_OPEN`] a person are finished for them, and finished ones past [`DONE_DAYS`] are
//! forgotten, as is what a deleted account still has. The messages stay where they are.
//!
//! A batch at a time, passing over items something else holds, so nobody's message or
//! Done waits for it: what it passes over waits for the next day.

use std::collections::BTreeSet;
use std::time::Duration;

use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::UserId;

use super::store::{from_items, visible};
use super::{DONE_DAYS, MAX_OPEN, MAX_OPEN_BY_ONE, OPEN_DAYS, announce};
use crate::app::AppState;
use crate::error::AppError;

/// How often it runs.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The most rows one statement changes.
const BATCH: usize = 1_000;

/// Tidy every inbox, and tell the devices of those whose list changed.
pub async fn sweep(state: &AppState) -> Result<(), AppError> {
    let mut owners = finish_old(&state.pool).await?;
    owners.extend(finish_beyond_the_most(&state.pool).await?);
    let owners: Vec<UserId> = owners.into_iter().map(UserId::from_uuid).collect();
    announce(state, &owners);
    forget_finished(&state.pool).await?;
    forget_deleted(&state.pool).await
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
        .bind(BATCH as i64)
        .fetch_all(pool)
        .await?;
        let last = batch.len() < BATCH;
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
    let mut changed = Vec::new();
    for owner in crowded {
        let beyond = beyond_the_most(pool, owner).await?;
        for batch in beyond.chunks(BATCH) {
            finish(pool, owner, batch).await?;
        }
        if !beyond.is_empty() {
            changed.push(owner);
        }
    }
    Ok(changed)
}

/// Which of `owner`'s open items don't fit in [`MAX_OPEN`]: the oldest, after what one
/// author has beyond [`MAX_OPEN_BY_ONE`]. Those the owner can't see now (from someone
/// they blocked, or in a channel they lost) are counted apart: they take no room from
/// what's listed, and their own pile ends somewhere too.
async fn beyond_the_most(pool: &PgPool, owner: Uuid) -> Result<Vec<Uuid>, AppError> {
    const SQL: &str = concat!(
        "WITH open AS (SELECT i.message_id, i.since, msg.author_id, (",
        visible!(),
        ") AS shown ",
        from_items!(),
        "WHERE i.user_id = $1 AND i.done_at IS NULL), \
         counted AS (SELECT *, row_number() OVER \
             (PARTITION BY shown, author_id ORDER BY since DESC, message_id DESC) AS nth \
             FROM open), \
         placed AS (SELECT message_id, row_number() OVER \
             (PARTITION BY shown ORDER BY nth > $3, since DESC, message_id DESC) AS place \
             FROM counted) \
         SELECT message_id FROM placed WHERE place > $2"
    );
    let beyond = sqlx::query_scalar(SQL)
        .bind(owner)
        .bind(MAX_OPEN)
        .bind(MAX_OPEN_BY_ONE);
    Ok(beyond.fetch_all(pool).await?)
}

/// Finish those of `owner`'s `messages` still open.
async fn finish(pool: &PgPool, owner: Uuid, messages: &[Uuid]) -> Result<(), AppError> {
    sqlx::query(
        "WITH free AS MATERIALIZED \
             (SELECT message_id FROM inbox_items WHERE user_id = $1 \
              AND message_id = ANY($2) AND done_at IS NULL FOR UPDATE SKIP LOCKED) \
         UPDATE inbox_items i SET done_at = now() FROM free \
         WHERE i.user_id = $1 AND i.message_id = free.message_id",
    )
    .bind(owner)
    .bind(messages)
    .execute(pool)
    .await?;
    Ok(())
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
        .bind(BATCH as i64)
        .execute(pool)
        .await?
        .rows_affected();
        if deleted < BATCH as u64 {
            return Ok(());
        }
    }
}

/// Delete what a deleted account still has: something written as it was emptied.
async fn forget_deleted(pool: &PgPool) -> Result<(), AppError> {
    loop {
        let deleted = sqlx::query(
            "WITH left_over AS MATERIALIZED \
                 (SELECT i.user_id, i.message_id FROM users u \
                  JOIN inbox_items i ON i.user_id = u.id WHERE u.deleted_at IS NOT NULL \
                  LIMIT $1 FOR UPDATE OF i SKIP LOCKED) \
             DELETE FROM inbox_items i USING left_over l \
             WHERE i.user_id = l.user_id AND i.message_id = l.message_id",
        )
        .bind(BATCH as i64)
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
