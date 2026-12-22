//! Saved messages: a person's own list of messages to come back to. Listing shows only
//! messages they can still read and that aren't deleted; nothing is told to anyone else.

use sqlx::PgPool;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::http::MessageDto;

use crate::authz::{self, readable_predicate};
use crate::db;
use crate::error::AppError;
use crate::messaging::{MessageRow, select_messages};

/// How many saved messages are listed at most.
pub const MAX_LISTED: i64 = 200;

/// Save (`on`) or unsave `message` in `channel` for `user`. Both are idempotent. A
/// message `user` can't read, or that isn't in `channel` or is deleted, is not found.
pub async fn set(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    message: MessageId,
    on: bool,
) -> Result<(), AppError> {
    let mut conn = pool.acquire().await?;
    if !on {
        sqlx::query("DELETE FROM saved_messages WHERE user_id = $1 AND message_id = $2")
            .bind(user.as_uuid())
            .bind(message.as_uuid())
            .execute(&mut *conn)
            .await?;
        return Ok(());
    }
    if !authz::can_read(&mut conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let saved = sqlx::query(
        "INSERT INTO saved_messages (user_id, message_id) \
         SELECT $1, m.id FROM messages m \
         WHERE m.id = $2 AND m.channel_id = $3 AND m.deleted_at IS NULL \
         ON CONFLICT (user_id, message_id) DO NOTHING",
    )
    .bind(user.as_uuid())
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .execute(&mut *conn)
    .await
    .map_err(db::not_found_if_gone)?
    .rows_affected();
    if saved == 0 {
        // Already saved, or not there to save.
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM saved_messages WHERE user_id = $1 AND message_id = $2)",
        )
        .bind(user.as_uuid())
        .bind(message.as_uuid())
        .fetch_one(&mut *conn)
        .await?;
        if !held {
            return Err(AppError::NotFound);
        }
    }
    Ok(())
}

/// `user`'s saved messages they can still read, newest saved first; those only in a
/// thread only for apps that speak threads (ADR-0015), and forums' only for apps that
/// show forums.
pub async fn list(
    pool: &PgPool,
    user: UserId,
    features: crate::features::ClientFeatures,
) -> Result<Vec<MessageDto>, AppError> {
    const SQL: &str = concat!(
        select_messages!(),
        "JOIN saved_messages s ON s.message_id = m.id JOIN channels c ON c.id = m.channel_id ",
        "WHERE s.user_id = $1 AND m.deleted_at IS NULL AND ($3 OR m.seq IS NOT NULL) ",
        "AND ($4 OR c.medium <> 'forum') AND ",
        readable_predicate!("$1"),
        " ORDER BY s.id DESC LIMIT $2"
    );
    let rows: Vec<MessageRow> = sqlx::query_as(SQL)
        .bind(user.as_uuid())
        .bind(MAX_LISTED)
        .bind(features.threads)
        .bind(features.forum)
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(MessageRow::into_dto).collect()
}
