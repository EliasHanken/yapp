//! Who is in a private channel (M1 slice 4c). Anyone in a private channel may add people
//! from its workspace; the owner and admins (when in the channel) may remove them, and so
//! may a temporary room's maker ([`crate::rooms`]); anyone may leave. While timed out you
//! may only leave. Someone who sees it by a role ([`crate::channel_access`]) is in it as long
//! as they have that role. Public channels include the whole workspace, and a direct-message
//! conversation's people are fixed (another set of people is another conversation).

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;

use crate::authz;
use crate::channel_bans;
use crate::error::AppError;
use crate::profiles::user_dto;
use crate::rooms;
use crate::standing::{self, Standing};

/// The people who can read `channel`, by username; everyone in it, for a conversation,
/// also those it still waits on.
pub async fn list(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
) -> Result<Vec<UserDto>, AppError> {
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM users u WHERE u.id IN (",
        authz::readers!("$1"),
        " UNION SELECT dm.user_id FROM channel_members dm JOIN channels d \
         ON d.id = dm.channel_id WHERE d.id = $1 AND d.kind = 'direct') \
         ORDER BY lower(u.username)",
    ))
    .bind(channel.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, username, display_name, avatar, bot)| {
            user_dto(id, username, display_name, avatar, bot)
        })
        .collect())
}

/// Add `target` (a member of the channel's workspace) to the private `channel`. Adding
/// someone already in it changes nothing. Returns the user whose view changed.
pub async fn add(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    target: UserId,
) -> Result<UserId, AppError> {
    let mut tx = pool.begin().await?;
    let workspace = private_channel(&mut tx, actor, channel).await?;
    // Being in the channel is enough, but not while timed out.
    Standing::of(&mut tx, actor, workspace).await?.may_act()?;
    rooms::ensure_may_add(&mut tx, actor, channel, target).await?;
    // Share-lock the target's workspace membership until commit, so a concurrent removal
    // from the workspace either waits and then deletes this row too, or wins and makes
    // this find no membership. Otherwise a row could outlive the membership and come
    // back to life if they rejoined.
    let member: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR SHARE",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if member.is_none() {
        return Err(AppError::NotFound);
    }
    if channel_bans::is_kept_out(&mut tx, target, channel).await? {
        return Err(AppError::Conflict(
            "a moderator is keeping them out of this channel",
        ));
    }
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(channel.as_uuid())
    .bind(target.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(target)
}

/// Remove `target` from the private `channel`, or leave it when `target` is `actor`.
pub async fn remove(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    target: UserId,
) -> Result<UserId, AppError> {
    let mut tx = pool.begin().await?;
    let workspace = private_channel(&mut tx, actor, channel).await?;
    if target != actor {
        match rooms::is_theirs(&mut tx, actor, channel).await? {
            true => Standing::of(&mut tx, actor, workspace).await?.may_act()?,
            false => {
                standing::ensure_may(&mut tx, actor, workspace, Power::ManageChannels).await?;
            }
        }
    }
    let done = sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(channel.as_uuid())
        .bind(target.as_uuid())
        .execute(&mut *tx)
        .await?;
    let was_added = done.rows_affected() > 0;
    // Only someone kept in: whoever else isn't there is as unknown as a wrong id.
    if authz::can_read(&mut tx, target, channel).await? {
        return Err(AppError::Conflict(match target == actor {
            true => "a role of yours opens this channel: put it down to leave",
            false => "a role of theirs opens this channel: take it from them instead",
        }));
    }
    if !was_added {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;
    Ok(target)
}

/// The workspace of `channel`, if it is a private channel `actor` is in; it stays until
/// the transaction ends.
async fn private_channel(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
) -> Result<WorkspaceId, AppError> {
    if !authz::can_read(conn, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    let found: Option<(Option<Uuid>, String)> =
        sqlx::query_as("SELECT workspace_id, kind FROM channels WHERE id = $1 FOR KEY SHARE")
            .bind(channel.as_uuid())
            .fetch_optional(conn)
            .await?;
    // A temporary room may have ended since.
    let (workspace, kind) = found.ok_or(AppError::NotFound)?;
    match (kind.as_str(), workspace) {
        ("private", Some(ws)) => Ok(WorkspaceId::from_uuid(ws)),
        ("public", _) => Err(AppError::InvalidRequest(
            "everyone in the workspace is in a public channel".into(),
        )),
        _ => Err(AppError::InvalidRequest(
            "a conversation's people can't change; start a new one".into(),
        )),
    }
}
