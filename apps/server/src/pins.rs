//! Pinned messages: a channel's shared list of messages worth keeping in view. In a
//! workspace's channels owners and admins pin (as they moderate there); in a
//! conversation anyone in it does, unless a block stands between them. Everyone who can
//! read the channel sees the list.

use sqlx::{PgConnection, PgPool};
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::http::MessageDto;

use crate::authz;
use crate::blocks;
use crate::error::AppError;
use crate::messaging::{MessageRow, select_messages};
use crate::workspaces;

/// How many messages one channel may have pinned.
pub const MAX_PER_CHANNEL: usize = 50;

/// May `user` pin in `channel`? Not found if they can't read it.
async fn check_may_pin(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    if !authz::can_read(conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let workspace: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1 AND kind <> 'direct'")
            .bind(channel.as_uuid())
            .fetch_optional(&mut *conn)
            .await?
            .flatten();
    let Some(ws) = workspace else {
        // A conversation: anyone in it, unless a block stands between them (as for
        // posting and editing there).
        if blocks::blocks_direct(conn, user, channel).await? {
            return Err(AppError::Forbidden);
        }
        return Ok(());
    };
    let role = workspaces::role_of(conn, user, yapp_domain::WorkspaceId::from_uuid(ws)).await?;
    if role.is_some_and(|r| r.manages_channels()) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Pin (`on`) or unpin `message` in `channel`. Both are idempotent. A message not in
/// `channel`, or deleted, is not found; a full channel is refused.
pub async fn set(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    message: MessageId,
    on: bool,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    check_may_pin(&mut tx, user, channel).await?;
    if !on {
        sqlx::query("DELETE FROM pins WHERE channel_id = $1 AND message_id = $2")
            .bind(channel.as_uuid())
            .bind(message.as_uuid())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(());
    }
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages \
         WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL)",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if !present {
        return Err(AppError::NotFound);
    }
    // One pin at a time per channel, so the limit holds under concurrent pins.
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(channel.as_uuid())
        .execute(&mut *tx)
        .await?;
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pins p JOIN messages m ON m.id = p.message_id \
         WHERE p.channel_id = $1 AND m.deleted_at IS NULL",
    )
    .bind(channel.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let inserted = sqlx::query(
        "INSERT INTO pins (channel_id, message_id, pinned_by) VALUES ($1, $2, $3) \
         ON CONFLICT (channel_id, message_id) DO NOTHING",
    )
    .bind(channel.as_uuid())
    .bind(message.as_uuid())
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 1 && held >= MAX_PER_CHANNEL as i64 {
        return Err(AppError::InvalidRequest(format!(
            "a channel holds at most {MAX_PER_CHANNEL} pinned messages; unpin one first"
        )));
    }
    tx.commit().await?;
    Ok(())
}

/// `channel`'s pinned messages, newest pinned first, if `user` can read it; those only
/// in a thread only for apps that speak threads (ADR-0015), and a forum's only for apps
/// that show forums.
pub async fn list(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    features: crate::features::ClientFeatures,
) -> Result<Vec<MessageDto>, AppError> {
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    const SQL: &str = concat!(
        select_messages!(),
        "JOIN pins p ON p.message_id = m.id JOIN channels c ON c.id = m.channel_id ",
        "WHERE p.channel_id = $1 AND m.channel_id = $1 AND m.deleted_at IS NULL ",
        "AND ($3 OR m.seq IS NOT NULL) AND ($4 OR c.medium <> 'forum') ",
        "ORDER BY p.id DESC LIMIT $2"
    );
    let rows: Vec<MessageRow> = sqlx::query_as(SQL)
        .bind(channel.as_uuid())
        .bind(MAX_PER_CHANNEL as i64)
        .bind(features.threads)
        .bind(features.forum)
        .fetch_all(&mut *conn)
        .await?;
    rows.into_iter().map(MessageRow::into_dto).collect()
}
