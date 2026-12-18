//! Reminders in the database, always by owner: a row is found only with its owner's id,
//! so nobody else can read, change or remove it, or learn it exists. A reminder is
//! listed only while its owner can read its message and the message isn't deleted.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};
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

/// What a reminder is set with.
pub struct Setting {
    pub at: OffsetDateTime,
    pub only_if_no_reply: bool,
}

/// Set `owner`'s reminder on `message` (in `channel`), or move the one there (a due one
/// waits again), and answer it as `list` would. The message must be one they can read,
/// not deleted, and one their app (`features`) can be sent, or nothing is kept;
/// `only_if_no_reply` only on their own.
pub async fn set(
    pool: &PgPool,
    owner: UserId,
    features: ClientFeatures,
    channel: ChannelId,
    message: MessageId,
    setting: Setting,
) -> Result<ReminderDto, AppError> {
    let mut tx = pool.begin().await?;
    if !authz::can_read(&mut tx, owner, channel).await? {
        return Err(AppError::NotFound);
    }
    // The same rules as the list's, so a reminder set is one the app is answered.
    let author: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.author_id FROM messages m JOIN channels c ON c.id = m.channel_id \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.deleted_at IS NULL \
         AND ($3 OR m.seq IS NOT NULL) AND ($4 OR c.medium <> 'forum')",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .bind(features.threads)
    .bind(features.forum)
    .fetch_optional(&mut *tx)
    .await?;
    let author = author.ok_or(AppError::NotFound)?;
    let Setting {
        at,
        only_if_no_reply,
    } = setting;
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
    // Those on a message deleted since, or that the owner can no longer read, can't be
    // seen or cleared (and would be dropped at their time): drop them now, so the count
    // is of all they hold, and coming back to a channel can't take them past the cap.
    const HIDDEN: &str = concat!(
        "DELETE FROM message_reminders r USING messages m, channels c \
         WHERE r.user_id = $1 AND m.id = r.message_id AND c.id = m.channel_id \
         AND (m.deleted_at IS NOT NULL OR NOT ",
        readable_predicate!("$1"),
        ")"
    );
    sqlx::query(HIDDEN)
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
    // Answered as it was set, from the same transaction.
    let set = list_in(&mut tx, owner, features, Some(message)).await?;
    let set = set.into_iter().next().ok_or(AppError::NotFound)?;
    tx.commit().await?;
    Ok(set)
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
/// first), then waiting ones (the soonest first).
/// Replies only in a thread only for apps that speak threads, forums' only for apps
/// that show forums, as for saved messages.
pub async fn list(
    pool: &PgPool,
    owner: UserId,
    features: ClientFeatures,
) -> Result<Vec<ReminderDto>, AppError> {
    let mut conn = pool.acquire().await?;
    list_in(&mut conn, owner, features, None).await
}

/// [`list`], on `conn`; only the one on `only`, if given.
async fn list_in(
    conn: &mut PgConnection,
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
        .fetch_all(&mut *conn)
        .await?;
    if held.is_empty() {
        return Ok(Vec::new());
    }
    const MESSAGES: &str = concat!(select_messages!(), "WHERE m.id = ANY($1)");
    let ids: Vec<Uuid> = held.iter().map(|h| h.message_id).collect();
    let rows: Vec<MessageRow> = sqlx::query_as(MESSAGES)
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await?;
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
