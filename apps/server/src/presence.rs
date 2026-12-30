//! Presence (M1 slice 7b). The status a person chose is stored; whether they are
//! connected is known only to the hub, which decides what others see (see hub.rs). Only
//! people who share a workspace or conversation with someone, or are their friend, see
//! their status, the same people who see their profile, less anyone with a block between
//! the two either way (they still see the profile). Their status sentence (`profile_extras.v1`) goes with
//! the status: it shows while they do, and a change to it counts as a change of choice.

use std::time::Instant;

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{Presence, SessionId, UserId};
use yapp_protocol::profile::StatusTextDto;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::{Chosen, Watchers};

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
    // First, so that nobody new is shown what they hide now, whatever becomes of the rest.
    state.hub.set_presence(user, chosen.clone(), rev);
    state.hub.send_presence_set(user, &chosen);
    let watchers = watchers(conn, user).await?;
    state.hub.announce_presence(user, &watchers);
    Ok(())
}

/// Who shares something with `$1`, as rows `s(user_id)`: a workspace, a conversation
/// both are accepted in (a request, DM safety, shares nothing yet), or a friendship.
macro_rules! sharers {
    () => {
        "(SELECT b.user_id FROM memberships a JOIN memberships b ON b.workspace_id = a.workspace_id \
          WHERE a.user_id = $1 AND b.user_id <> $1 \
          UNION SELECT b.user_id FROM channel_members a JOIN channel_members b ON b.channel_id = a.channel_id \
          WHERE a.user_id = $1 AND b.user_id <> $1 AND a.request IS NULL AND b.request IS NULL \
          UNION SELECT f.user_hi FROM friendships f WHERE f.user_lo = $1 \
          UNION SELECT f.user_lo FROM friendships f WHERE f.user_hi = $1) s "
    };
}

/// A condition on a [`sharers`] row: no block lies between `$1` and them, either way.
macro_rules! unblocked {
    () => {
        "NOT EXISTS (SELECT 1 FROM user_blocks k WHERE \
         (k.blocker_id = $1 AND k.blocked_id = s.user_id) OR (k.blocked_id = $1 AND k.blocker_id = s.user_id))"
    };
}

/// Everyone who sees `user`'s presence, not `user`: who shares something with them, but
/// no one with a block between them either way. Symmetric, so it's also whose presence
/// `user` sees. The first line only: the hub checks blocks and friendships again as it
/// sends, since a list read just before a block or a friendship change is stale
/// (hub/blocks.rs, hub/friends.rs).
pub async fn watchers(conn: &mut PgConnection, user: UserId) -> Result<Watchers, AppError> {
    users(
        conn,
        user,
        concat!("SELECT s.user_id FROM ", sharers!(), "WHERE ", unblocked!()),
    )
    .await
}

/// Everyone who shares something with `user`, block or not: the people told when their
/// name or picture changes. A block hides presence, not that someone exists.
pub async fn sharers(conn: &mut PgConnection, user: UserId) -> Result<Watchers, AppError> {
    users(conn, user, concat!("SELECT s.user_id FROM ", sharers!())).await
}

async fn users(
    conn: &mut PgConnection,
    user: UserId,
    sql: &'static str,
) -> Result<Watchers, AppError> {
    let read_at = Instant::now();
    let ids: Vec<Uuid> = sqlx::query_scalar(sql)
        .bind(user.as_uuid())
        .fetch_all(&mut *conn)
        .await?;
    Ok(Watchers {
        users: ids.into_iter().map(UserId::from_uuid).collect(),
        read_at,
    })
}

/// `user`'s friends, less anyone with a block between them either way: who may see what
/// they're doing ([`crate::doing`]). Nobody who only shares something with them. The hub
/// corrects it as it sends, as it does [`watchers`].
pub async fn friends(pool: &PgPool, user: UserId) -> Result<Watchers, AppError> {
    let mut conn = pool.acquire().await?;
    users(
        &mut conn,
        user,
        concat!(
            "SELECT s.user_id FROM \
             (SELECT f.user_hi AS user_id FROM friendships f WHERE f.user_lo = $1 \
              UNION SELECT f.user_lo FROM friendships f WHERE f.user_hi = $1) s WHERE ",
            unblocked!()
        ),
    )
    .await
}

/// Do `a` and `b` share something, block or not? [`sharers`] for one pair.
pub async fn shares(conn: &mut PgConnection, a: UserId, b: UserId) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM ",
        sharers!(),
        "WHERE s.user_id = $2)"
    ))
    .bind(a.as_uuid())
    .bind(b.as_uuid())
    .fetch_one(&mut *conn)
    .await?)
}

/// [`watchers`] on a connection of its own.
pub async fn watchers_of(pool: &PgPool, user: UserId) -> Result<Watchers, AppError> {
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
