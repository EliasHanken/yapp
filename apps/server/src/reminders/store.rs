//! Reminders in the database, always by owner: a row is found only with its owner's id,
//! so nobody else can read, change or remove it, or learn it exists. A reminder is
//! listed only while its owner can read its message and the message isn't deleted.

use std::collections::HashMap;

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, MAX_REMINDERS, MessageId, UserId, check_send_at};
use yapp_protocol::reminders::ReminderDto;

use crate::authz::{self, readable_predicate};
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::messaging::{MessageRow, select_messages};

/// A time a reminder may be set for: ahead of now, within a year.
pub fn remind_at(at: OffsetDateTime) -> Result<OffsetDateTime, AppError> {
    let ahead = (at - OffsetDateTime::now_utc()).whole_milliseconds();
    match check_send_at(i64::try_from(ahead).unwrap_or(i64::MAX)) {
        Ok(()) => Ok(at),
        Err(yapp_domain::SendAtError::Past) => {
            Err(AppError::InvalidRequest("that time has passed".into()))
        }
        Err(yapp_domain::SendAtError::TooFar) => Err(AppError::InvalidRequest(
            "a reminder can be at most a year ahead".into(),
        )),
    }
}

/// Set `owner`'s reminder on `message` (in `channel`) for `at`, or move the one there
/// (a due one waits again). The message must be one they can read and not deleted;
/// `only_if_no_reply` only on their own.
pub async fn set(
    pool: &PgPool,
    owner: UserId,
    channel: ChannelId,
    message: MessageId,
    at: OffsetDateTime,
    only_if_no_reply: bool,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    if !authz::can_read(&mut tx, owner, channel).await? {
        return Err(AppError::NotFound);
    }
    let author: Option<Uuid> = sqlx::query_scalar(
        "SELECT author_id FROM messages WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let author = author.ok_or(AppError::NotFound)?;
    if only_if_no_reply && author != owner.as_uuid() {
        return Err(AppError::InvalidRequest(
            "only your own messages can wait for a reply".into(),
        ));
    }
    // One owner's reminders in turn, so the count below holds.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(owner.as_uuid())
        .execute(&mut *tx)
        .await?;
    let others: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM message_reminders WHERE user_id = $1 AND message_id <> $2",
    )
    .bind(owner.as_uuid())
    .bind(message.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if others >= MAX_REMINDERS as i64 {
        return Err(AppError::InvalidRequest(format!(
            "you can have at most {MAX_REMINDERS} reminders: clear some first"
        )));
    }
    sqlx::query(
        "INSERT INTO message_reminders (user_id, message_id, remind_at, only_if_no_reply) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (user_id, message_id) DO UPDATE \
         SET remind_at = excluded.remind_at, only_if_no_reply = excluded.only_if_no_reply, \
             due_since = NULL, created_at = now()",
    )
    .bind(owner.as_uuid())
    .bind(message.as_uuid())
    .bind(at)
    .bind(only_if_no_reply)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Clear `owner`'s reminder on `message`; whether there was one.
pub async fn clear(pool: &PgPool, owner: UserId, message: MessageId) -> Result<bool, AppError> {
    let removed =
        sqlx::query("DELETE FROM message_reminders WHERE user_id = $1 AND message_id = $2")
            .bind(owner.as_uuid())
            .bind(message.as_uuid())
            .execute(pool)
            .await?
            .rows_affected();
    Ok(removed > 0)
}

/// A reminder as stored, before its message is read.
#[derive(sqlx::FromRow)]
struct Held {
    message_id: Uuid,
    remind_at: OffsetDateTime,
    only_if_no_reply: bool,
    due_since: Option<OffsetDateTime>,
}

/// `owner`'s reminders on messages they can read now, due ones first (the latest
/// first), then waiting ones (the soonest first); only the one on `only`, if given.
/// Replies only in a thread only for apps that speak threads, forums' only for apps
/// that show forums, as for saved messages.
pub async fn list(
    pool: &PgPool,
    owner: UserId,
    features: ClientFeatures,
    only: Option<MessageId>,
) -> Result<Vec<ReminderDto>, AppError> {
    const HELD: &str = concat!(
        "SELECT r.message_id, r.remind_at, r.only_if_no_reply, r.due_since \
         FROM message_reminders r JOIN messages m ON m.id = r.message_id \
         JOIN channels c ON c.id = m.channel_id \
         WHERE r.user_id = $1 AND m.deleted_at IS NULL AND ($2 OR m.seq IS NOT NULL) \
         AND ($3 OR c.medium <> 'forum') AND ($4::uuid IS NULL OR r.message_id = $4) AND ",
        readable_predicate!("$1"),
        " ORDER BY r.due_since DESC NULLS LAST, r.remind_at, r.message_id LIMIT $5"
    );
    let held: Vec<Held> = sqlx::query_as(HELD)
        .bind(owner.as_uuid())
        .bind(features.threads)
        .bind(features.forum)
        .bind(only.map(|m| m.as_uuid()))
        .bind(MAX_REMINDERS as i64)
        .fetch_all(pool)
        .await?;
    if held.is_empty() {
        return Ok(Vec::new());
    }
    const MESSAGES: &str = concat!(select_messages!(), "WHERE m.id = ANY($1)");
    let ids: Vec<Uuid> = held.iter().map(|h| h.message_id).collect();
    let rows: Vec<MessageRow> = sqlx::query_as(MESSAGES).bind(&ids).fetch_all(pool).await?;
    let mut messages = HashMap::with_capacity(rows.len());
    for row in rows {
        let dto = row.into_dto()?;
        messages.insert(dto.id, dto);
    }
    Ok(held
        .into_iter()
        .filter_map(|h| {
            Some(ReminderDto {
                message: messages.remove(&MessageId::from_uuid(h.message_id))?,
                remind_at: h.remind_at,
                only_if_no_reply: h.only_if_no_reply,
                due_since: h.due_since,
            })
        })
        .collect())
}
