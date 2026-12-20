//! Presence (M1 slice 7b). The status a person chose is stored; whether they are
//! connected is known only to the hub, which decides what others see (see hub.rs). Only
//! people who share a workspace or conversation with someone see their status, the same
//! people who see their profile. Their status sentence (`profile_extras.v1`) goes with
//! the status: it shows while they do, and a change to it counts as a change of choice.

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{Presence, SessionId, UserId};
use yapp_protocol::profile::StatusTextDto;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Chosen;

/// The status and sentence `user` chose, and their change counter.
pub async fn chosen(pool: &PgPool, user: UserId) -> Result<(Chosen, i64), AppError> {
    let row: (String, Option<String>, Option<OffsetDateTime>, i64) = sqlx::query_as(
        "SELECT presence, status_text, status_clear_at, presence_rev FROM users WHERE id = $1",
    )
    .bind(user.as_uuid())
    .fetch_one(pool)
    .await?;
    chosen_from(row)
}

/// A stored choice: (presence, status text, its end, change counter).
pub(crate) fn chosen_from(
    (presence, text, clear_at, rev): (String, Option<String>, Option<OffsetDateTime>, i64),
) -> Result<(Chosen, i64), AppError> {
    let presence = Presence::parse(&presence)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("stored presence {presence:?}")))?;
    let status_text = text.map(|text| StatusTextDto { text, clear_at });
    Ok((
        Chosen {
            presence,
            status_text,
        },
        rev,
    ))
}

/// `user`'s choice changed to `chosen` (counter `rev`), as stored: tell their own
/// devices, and show it to watchers if that changes what they see.
pub async fn changed(
    state: &AppState,
    conn: &mut PgConnection,
    user: UserId,
    chosen: Chosen,
    rev: i64,
) -> Result<(), AppError> {
    let watchers = watchers(conn, user).await?;
    state.hub.set_presence(user, chosen.clone(), rev);
    state.hub.send_presence_set(user, &chosen);
    state.hub.announce_presence(user, &watchers);
    Ok(())
}

/// Everyone who shares a workspace or conversation with `user`, not `user`. A conversation
/// counts only between its accepted members: a request (DM safety) shares nothing yet.
pub async fn watchers(conn: &mut PgConnection, user: UserId) -> Result<Vec<UserId>, AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT b.user_id FROM memberships a JOIN memberships b ON b.workspace_id = a.workspace_id \
         WHERE a.user_id = $1 AND b.user_id <> $1 \
         UNION SELECT b.user_id FROM channel_members a JOIN channel_members b ON b.channel_id = a.channel_id \
         WHERE a.user_id = $1 AND b.user_id <> $1 AND a.request IS NULL AND b.request IS NULL",
    )
    .bind(user.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(ids.into_iter().map(UserId::from_uuid).collect())
}

/// [`watchers`] on a connection of its own.
pub async fn watchers_of(pool: &PgPool, user: UserId) -> Result<Vec<UserId>, AppError> {
    let mut conn = pool.acquire().await?;
    watchers(&mut conn, user).await
}

/// `session`'s device is idle or in use again: tell watchers if that changes what
/// they see.
pub async fn set_idle(
    state: &AppState,
    user: UserId,
    session: SessionId,
    idle: bool,
) -> Result<(), AppError> {
    state.hub.set_idle(user, session, idle);
    let watchers = watchers_of(&state.pool, user).await?;
    state.hub.announce_presence(user, &watchers);
    Ok(())
}

/// `user` chooses `presence`: store it, tell their own devices, and show it to watchers.
pub async fn set(state: &AppState, user: UserId, presence: Presence) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    let row = sqlx::query_as(
        "UPDATE users SET presence = $2, presence_rev = presence_rev + 1 WHERE id = $1 \
         RETURNING presence, status_text, status_clear_at, presence_rev",
    )
    .bind(user.as_uuid())
    .bind(presence.as_str())
    .fetch_one(&mut *conn)
    .await?;
    let (chosen, rev) = chosen_from(row)?;
    changed(state, &mut conn, user, chosen, rev).await
}
