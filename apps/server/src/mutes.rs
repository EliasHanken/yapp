//! Muting a channel or conversation: a person's own setting, kept here so all their
//! devices show it. Nobody else is told or affected.

use sqlx::PgPool;
use yapp_domain::{ChannelId, UserId};

use crate::authz;
use crate::error::AppError;

/// Mute (`on`) or unmute `channel` for `user`; both are idempotent. A channel `user`
/// can't read is not found, as one that doesn't exist.
pub async fn set(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    on: bool,
) -> Result<(), AppError> {
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let sql = if on {
        "INSERT INTO channel_mutes (user_id, channel_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM channel_mutes WHERE user_id = $1 AND channel_id = $2"
    };
    sqlx::query(sql)
        .bind(user.as_uuid())
        .bind(channel.as_uuid())
        .execute(&mut *conn)
        .await?;
    Ok(())
}
