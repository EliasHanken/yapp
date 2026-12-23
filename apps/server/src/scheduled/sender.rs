//! Sends scheduled messages when they're due. Each goes out in one transaction: the row
//! is locked (skipped if an edit or cancel holds it, and tried on the next round), the
//! message is posted with the read and post rules checked again, and the row is removed,
//! all committed together. So a cancel or edit that succeeded always came first, and a
//! crash leaves either nothing done or everything. A post the rules refuse marks the row
//! failed instead, for the author to see. Due rows are looked for at start-up and then
//! every [`crate::app::Config::scheduled_every`], so a restart sends what fell due while
//! the server was down.

use std::time::Duration;

use sqlx::{Connection as _, PgConnection};
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, UserId};

use super::store::{Row, columns};
use crate::app::AppState;
use crate::error::AppError;
use crate::messaging::{self, Content, PostOutcome, Seen};

/// How often due messages are looked for, by default.
pub const SEND_EVERY: Duration = Duration::from_secs(1);

/// The most sent in one round; the rest wait for the next.
const BATCH: i64 = 100;

/// Send due messages, bring due reminders and tell of events that start, until shutdown.
pub fn spawn_sender(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(state.config.scheduled_every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = send_due(&state).await {
                tracing::warn!(error = %e, "sending scheduled messages failed");
            }
            // Reminders ride on the same clock (beta slice 9).
            if let Err(e) = crate::reminders::bring_due(&state).await {
                tracing::warn!(error = %e, "bringing reminders due failed");
            }
            // And so do events' reminders.
            if let Err(e) = crate::channel_events::tell_due(&state).await {
                tracing::warn!(error = %e, "telling of events failed");
            }
        }
    });
}

async fn send_due(state: &AppState) -> Result<(), AppError> {
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM scheduled_messages WHERE failed IS NULL AND send_at <= now() \
         ORDER BY send_at LIMIT $1",
    )
    .bind(BATCH)
    .fetch_all(&state.pool)
    .await?;
    for id in due {
        // One failing doesn't hold up the rest; it's tried again next round.
        if let Err(e) = send_one(state, id).await {
            tracing::warn!(error = %e, %id, "sending a scheduled message failed");
        }
    }
    Ok(())
}

async fn send_one(state: &AppState, id: Uuid) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    // Still due and waiting (an edit may have moved it), and not held by an edit or a
    // cancel: those finish first, and this sees their result next round.
    let row: Option<Row> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM scheduled_messages WHERE id = $1 AND failed IS NULL \
         AND send_at <= now() FOR UPDATE SKIP LOCKED"
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else { return Ok(()) };
    let author = UserId::from_uuid(row.author_id);
    // What went out, if it did (else it's marked failed, or waits its turn).
    let sent = match post(&mut tx, &row).await? {
        Attempt::Later(wait_s) => {
            // Slow mode (beta slice 5b): due again when its author's turn comes.
            sqlx::query(
                "UPDATE scheduled_messages SET send_at = now() + make_interval(secs => $2) \
                 WHERE id = $1",
            )
            .bind(id)
            .bind(f64::from(u32::try_from(wait_s).unwrap_or(u32::MAX)))
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        Attempt::Sent(posted) => {
            sqlx::query("DELETE FROM scheduled_messages WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            Some((ChannelId::from_uuid(row.channel_id), *posted))
        }
        Attempt::Refused(reason) => {
            sqlx::query("UPDATE scheduled_messages SET failed = $2 WHERE id = $1")
                .bind(id)
                .bind(reason)
                .execute(&mut *tx)
                .await?;
            None
        }
    };
    tx.commit().await?;
    if let Some((channel, posted)) = sent {
        state.events_queued();
        crate::chat::publish_post(state, channel, &posted);
    }
    super::http::announce(state, author).await;
    Ok(())
}

/// What came of trying to send a due message.
enum Attempt {
    Sent(Box<messaging::Posted>),
    /// The rules refuse it now, said for the author.
    Refused(String),
    /// Not yet: its author's turn under slow mode comes in this many seconds.
    Later(u64),
}

/// Post `row` as its author's message, in a savepoint so a refused post leaves `tx` as it
/// was.
async fn post(tx: &mut PgConnection, row: &Row) -> Result<Attempt, AppError> {
    let content = match Content::new(&row.body, Vec::new()) {
        Ok(content) => content
            .replying_to(row.reply_to.map(MessageId::from_uuid))
            .in_thread(row.thread_root.map(MessageId::from_uuid))
            .silently(row.silent)
            .having_seen(Seen::Unknown),
        Err(e) => return Ok(Attempt::Refused(refusal(&e).unwrap_or_default())),
    };
    let mut savepoint = tx.begin().await?;
    let posted = messaging::post_in(
        &mut savepoint,
        UserId::from_uuid(row.author_id),
        ChannelId::from_uuid(row.channel_id),
        ClientMessageId::from_uuid(row.client_message_id),
        &content,
    )
    .await;
    match posted {
        // A replay: a send that committed before a crash took it off the queue.
        // A scheduled message is never held (it isn't `holdable`): a hold is a block.
        Ok(PostOutcome::Held(_)) => {
            savepoint.rollback().await?;
            Ok(Attempt::Refused(
                crate::word_filter::DEFAULT_NOTE.to_owned() + ".",
            ))
        }
        Ok(PostOutcome::Created(p) | PostOutcome::Replayed(p)) => {
            savepoint.commit().await?;
            Ok(Attempt::Sent(Box::new(p)))
        }
        Err(AppError::RateLimited {
            retry_after_s,
            limit: Some(yapp_protocol::http::RateLimitKind::SlowMode),
        }) => {
            savepoint.rollback().await?;
            Ok(Attempt::Later(retry_after_s.max(1)))
        }
        Err(e) => match refusal(&e) {
            Some(reason) => {
                savepoint.rollback().await?;
                Ok(Attempt::Refused(reason))
            }
            None => Err(e),
        },
    }
}

/// Why the rules refuse a post now, for the author; `None` for a fault worth retrying.
fn refusal(e: &AppError) -> Option<String> {
    match e {
        AppError::NotFound => Some("You can no longer post there.".into()),
        AppError::LimitedHere(_) => Some("Only some roles may post there now.".into()),
        AppError::Forbidden => Some("You can't send messages to this person now.".into()),
        AppError::InvalidRequest(why) => Some(format!("It couldn't be sent: {why}.")),
        AppError::TimedOut(_) => Some("You were timed out here when it was due.".into()),
        AppError::Filtered(note) => Some(format!("{note}.")),
        AppError::RulesNotAccepted => {
            Some("This workspace has rules to agree to first; it wasn't sent.".into())
        }
        _ => None,
    }
}
