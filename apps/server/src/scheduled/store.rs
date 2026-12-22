//! Scheduled messages in the database, always by author: a row is found only with its
//! author's id, so nobody else can read, change or remove it, or learn it exists.

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ClientMessageId, MAX_SCHEDULED_PER_AUTHOR, MessageBody, MessageId,
    ScheduledMessageId, UserId, check_send_at,
};
use yapp_protocol::scheduled::{EditScheduledRequest, ScheduledMessageDto};

use crate::authz;
use crate::error::AppError;

/// The columns [`Row`] reads.
macro_rules! columns {
    () => {
        "id, author_id, channel_id, client_message_id, body, reply_to, thread_root, silent, \
         send_at, failed"
    };
}
pub(super) use columns;

/// A scheduled message as stored.
#[derive(FromRow)]
pub(super) struct Row {
    pub id: Uuid,
    pub author_id: Uuid,
    pub channel_id: Uuid,
    pub client_message_id: Uuid,
    pub body: String,
    pub reply_to: Option<Uuid>,
    pub thread_root: Option<Uuid>,
    pub silent: bool,
    pub send_at: OffsetDateTime,
    pub failed: Option<String>,
}

impl Row {
    pub fn into_dto(self) -> ScheduledMessageDto {
        ScheduledMessageDto {
            id: ScheduledMessageId::from_uuid(self.id),
            channel_id: ChannelId::from_uuid(self.channel_id),
            client_message_id: ClientMessageId::from_uuid(self.client_message_id),
            body: self.body,
            reply_to: self.reply_to.map(MessageId::from_uuid),
            thread_root: self.thread_root.map(MessageId::from_uuid),
            silent: self.silent,
            send_at: self.send_at,
            failed: self.failed,
        }
    }
}

/// A message to schedule, checked: text that may be sent, at a time ahead.
pub struct Draft {
    pub client_message_id: ClientMessageId,
    pub body: MessageBody,
    pub reply_to: Option<MessageId>,
    pub thread_root: Option<MessageId>,
    pub silent: bool,
    pub send_at: OffsetDateTime,
}

/// Text a scheduled message may carry: what a message may.
pub fn body(text: &str) -> Result<MessageBody, AppError> {
    MessageBody::parse(text).map_err(|e| AppError::InvalidRequest(e.to_string()))
}

/// A time a scheduled message may go out at: ahead of now, within the limit.
pub fn send_at(at: OffsetDateTime) -> Result<OffsetDateTime, AppError> {
    let ahead = (at - OffsetDateTime::now_utc()).whole_milliseconds();
    check_send_at(i64::try_from(ahead).unwrap_or(i64::MAX))
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    Ok(at)
}

/// Schedule `draft` as `author`'s in `channel`, which they must be able to post in now.
/// The same key again answers the first, with `false`.
pub async fn create(
    pool: &PgPool,
    author: UserId,
    channel: ChannelId,
    draft: Draft,
) -> Result<(bool, ScheduledMessageDto), AppError> {
    let mut tx = pool.begin().await?;
    if !authz::can_post(&mut tx, author, channel).await? {
        return Err(AppError::NotFound);
    }
    // A new post needs a title, which a scheduled message hasn't: refused now rather
    // than failing when it's due. A reply in a post is fine.
    if draft.thread_root.is_none() {
        let medium: String = sqlx::query_scalar("SELECT medium FROM channels WHERE id = $1")
            .bind(channel.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
        if medium == yapp_domain::ChannelMedium::Forum.as_str() {
            return Err(AppError::InvalidRequest(
                "a new post in a forum can't be scheduled".into(),
            ));
        }
    }
    // It may well have ended by then, and the message with it.
    if crate::rooms::is_room(&mut tx, channel).await? {
        return Err(AppError::InvalidRequest(
            "a message to a temporary room can't be scheduled: the room may be gone by then".into(),
        ));
    }
    // One author's schedules in turn, so the count below holds.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(author.as_uuid())
        .execute(&mut *tx)
        .await?;
    let existing: Option<Row> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM scheduled_messages WHERE author_id = $1 AND client_message_id = $2"
    ))
    .bind(author.as_uuid())
    .bind(draft.client_message_id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = existing {
        if row.channel_id != channel.as_uuid() {
            return Err(reused());
        }
        return Ok((false, row.into_dto()));
    }
    let sent: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE author_id = $1 AND client_message_id = $2)",
    )
    .bind(author.as_uuid())
    .bind(draft.client_message_id.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if sent {
        return Err(reused());
    }
    let waiting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM scheduled_messages WHERE author_id = $1")
            .bind(author.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if waiting >= MAX_SCHEDULED_PER_AUTHOR as i64 {
        return Err(AppError::InvalidRequest(format!(
            "you can have at most {MAX_SCHEDULED_PER_AUTHOR} messages waiting to be sent"
        )));
    }
    for answered in [draft.reply_to, draft.thread_root].into_iter().flatten() {
        in_channel(&mut tx, channel, answered).await?;
    }
    let row: Row = sqlx::query_as(concat!(
        "INSERT INTO scheduled_messages (id, author_id, channel_id, client_message_id, body, \
         reply_to, thread_root, silent, send_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         RETURNING ",
        columns!()
    ))
    .bind(ScheduledMessageId::new().as_uuid())
    .bind(author.as_uuid())
    .bind(channel.as_uuid())
    .bind(draft.client_message_id.as_uuid())
    .bind(draft.body.as_str())
    .bind(draft.reply_to.map(|m| m.as_uuid()))
    .bind(draft.thread_root.map(|m| m.as_uuid()))
    .bind(draft.silent)
    .bind(draft.send_at)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((true, row.into_dto()))
}

fn reused() -> AppError {
    AppError::InvalidRequest("client_message_id reused".into())
}

/// A message being answered must be in the channel (the rest is checked when it's sent).
async fn in_channel(
    conn: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
) -> Result<(), AppError> {
    let here: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE id = $1 AND channel_id = $2)",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_one(conn)
    .await?;
    match here {
        true => Ok(()),
        false => Err(AppError::InvalidRequest(
            "the message answered isn't in this channel".into(),
        )),
    }
}

/// `author`'s scheduled messages, soonest first.
pub async fn list(pool: &PgPool, author: UserId) -> Result<Vec<ScheduledMessageDto>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM scheduled_messages WHERE author_id = $1 ORDER BY send_at, id"
    ))
    .bind(author.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Row::into_dto).collect())
}

/// Change `author`'s scheduled message `id` while it waits. Waits for a send under way to
/// finish; then a sent one is gone (`NotFound`), and a failed one can only be removed.
pub async fn edit(
    pool: &PgPool,
    author: UserId,
    id: ScheduledMessageId,
    edit: EditScheduledRequest,
) -> Result<ScheduledMessageDto, AppError> {
    let body = edit.body.as_deref().map(body).transpose()?;
    let send_at = edit.send_at.map(send_at).transpose()?;
    let mut tx = pool.begin().await?;
    let row: Row = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM scheduled_messages WHERE id = $1 AND author_id = $2 FOR UPDATE"
    ))
    .bind(id.as_uuid())
    .bind(author.as_uuid())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    if row.failed.is_some() {
        return Err(AppError::InvalidRequest(
            "it couldn't be sent: remove it, and send it again".into(),
        ));
    }
    let row: Row = sqlx::query_as(concat!(
        "UPDATE scheduled_messages SET body = coalesce($2, body), \
         send_at = coalesce($3, send_at), silent = coalesce($4, silent) \
         WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(row.id)
    .bind(body.as_ref().map(MessageBody::as_str))
    .bind(send_at)
    .bind(edit.silent)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row.into_dto())
}

/// Remove `author`'s scheduled message `id`, unless it has been sent (`NotFound`). Waits
/// for a send under way to finish, so a cancel that succeeds means it never went out.
pub async fn cancel(pool: &PgPool, author: UserId, id: ScheduledMessageId) -> Result<(), AppError> {
    let removed = sqlx::query("DELETE FROM scheduled_messages WHERE id = $1 AND author_id = $2")
        .bind(id.as_uuid())
        .bind(author.as_uuid())
        .execute(pool)
        .await?
        .rows_affected();
    match removed {
        0 => Err(AppError::NotFound),
        _ => Ok(()),
    }
}
