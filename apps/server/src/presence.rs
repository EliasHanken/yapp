//! Presence (M1 slice 7b). The status a person chose is stored; whether they are
//! connected is known only to the hub, which decides what others see (see hub.rs). Only
//! people who share a workspace or conversation with someone see their status, the same
//! people who see their profile.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{Presence, UserId};

use crate::app::AppState;
use crate::error::AppError;

/// The status `user` chose.
pub async fn chosen(pool: &PgPool, user: UserId) -> Result<Presence, AppError> {
    let stored: String = sqlx::query_scalar("SELECT presence FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_one(pool)
        .await?;
    Presence::parse(&stored)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("stored presence {stored:?}")))
}

/// Everyone who shares a workspace or conversation with `user`, not `user`.
pub async fn watchers(conn: &mut PgConnection, user: UserId) -> Result<Vec<UserId>, AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT b.user_id FROM memberships a JOIN memberships b ON b.workspace_id = a.workspace_id \
         WHERE a.user_id = $1 AND b.user_id <> $1 \
         UNION SELECT b.user_id FROM channel_members a JOIN channel_members b ON b.channel_id = a.channel_id \
         WHERE a.user_id = $1 AND b.user_id <> $1",
    )
    .bind(user.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(ids.into_iter().map(UserId::from_uuid).collect())
}

/// `user` chooses `presence`: store it, tell their own devices, and show it to watchers.
pub async fn set(state: &AppState, user: UserId, presence: Presence) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    sqlx::query("UPDATE users SET presence = $2 WHERE id = $1")
        .bind(user.as_uuid())
        .bind(presence.as_str())
        .execute(&mut *conn)
        .await?;
    let watchers = watchers(&mut conn, user).await?;
    state.hub.set_presence(user, presence);
    state.hub.send_presence_set(user, presence);
    state.hub.announce_presence(user, &watchers);
    Ok(())
}
