//! Blocking people (M1 slice 9). A block is the blocker's alone: the person blocked isn't
//! told and can't list it. Between the two, a one-to-one conversation takes no new
//! messages either way, and neither can start a conversation with the other. Shared
//! workspace channels are unaffected (moderators handle those); hiding a blocked
//! person's messages there is up to the blocker's app.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::UserDto;

use crate::error::AppError;
use crate::profiles::user_dto;

/// Block (`on`) or unblock `target`. Both are idempotent.
pub async fn set(pool: &PgPool, me: UserId, target: UserId, on: bool) -> Result<(), AppError> {
    if target == me {
        return Err(AppError::InvalidRequest("you can't block yourself".into()));
    }
    if !on {
        sqlx::query("DELETE FROM user_blocks WHERE blocker_id = $1 AND blocked_id = $2")
            .bind(me.as_uuid())
            .bind(target.as_uuid())
            .execute(pool)
            .await?;
        return Ok(());
    }
    let done = sqlx::query(
        "INSERT INTO user_blocks (blocker_id, blocked_id) SELECT $1, id FROM users WHERE id = $2 \
         ON CONFLICT DO NOTHING",
    )
    .bind(me.as_uuid())
    .bind(target.as_uuid())
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1)")
            .bind(target.as_uuid())
            .fetch_one(pool)
            .await?;
        if !exists {
            return Err(AppError::NotFound);
        }
    }
    Ok(())
}

/// The people `me` blocked, most recent first.
pub async fn list(pool: &PgPool, me: UserId) -> Result<Vec<UserDto>, AppError> {
    let rows: Vec<(Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id FROM user_blocks b \
         JOIN users u ON u.id = b.blocked_id WHERE b.blocker_id = $1 ORDER BY b.created_at DESC",
    )
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, un, dn, av)| user_dto(id, un, dn, av))
        .collect())
}

/// Has `me` blocked, or been blocked by, any of `others`?
pub async fn any_between(
    db: &mut PgConnection,
    me: UserId,
    others: &[Uuid],
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_blocks WHERE \
         (blocker_id = $1 AND blocked_id = ANY($2)) OR (blocked_id = $1 AND blocker_id = ANY($2)))",
    )
    .bind(me.as_uuid())
    .bind(others)
    .fetch_one(db)
    .await?)
}

/// Is `channel` a one-to-one conversation between `author` and someone with a block
/// between them?
pub async fn blocks_direct(
    db: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    let others: Vec<Uuid> = sqlx::query_scalar(
        "SELECT cm.user_id FROM channels c JOIN channel_members cm ON cm.channel_id = c.id \
         WHERE c.id = $1 AND c.kind = 'direct' AND cm.user_id <> $2",
    )
    .bind(channel.as_uuid())
    .bind(author.as_uuid())
    .fetch_all(&mut *db)
    .await?;
    if others.len() != 1 {
        return Ok(false);
    }
    any_between(db, author, &others).await
}
