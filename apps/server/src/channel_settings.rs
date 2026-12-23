//! A workspace channel's name and topic (one short line under the name), set by its
//! owners and admins, and its slow mode, set by its moderators too (beta slice 5b).
//! Conversations have none of them. Everyone who can read the channel is told it
//! changed.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, ChannelName, Power, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::peace::{SLOW_MODE_MAX_S, SLOW_MODE_MIN_S};

use crate::authz;
use crate::db;
use crate::error::AppError;
use crate::standing;
use crate::workspaces;

/// The longest topic, in characters.
pub const MAX_CHARS: usize = 250;

/// `topic` as stored: trimmed, one line, at most [`MAX_CHARS`].
fn parse(topic: &str) -> Result<&str, AppError> {
    let topic = topic.trim();
    if topic.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest("a topic is one line".into()));
    }
    if topic.chars().count() > MAX_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a topic is at most {MAX_CHARS} characters"
        )));
    }
    Ok(topic)
}

/// A workspace channel `actor` may change.
pub(crate) struct Managed {
    pub workspace: WorkspaceId,
    pub public: bool,
}

/// Check that `actor` may change `channel`'s `what` (for the error) with `power`: one
/// they can't read is not found, a conversation has none, and only roles with `power`
/// may.
pub(crate) async fn managed(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    what: &str,
    power: Power,
) -> Result<Managed, AppError> {
    if !authz::can_read(conn, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    let (workspace, kind): (Option<Uuid>, String) =
        sqlx::query_as("SELECT workspace_id, kind FROM channels WHERE id = $1")
            .bind(channel.as_uuid())
            .fetch_one(&mut *conn)
            .await?;
    let Some(workspace) = workspace.filter(|_| kind != "direct") else {
        return Err(AppError::InvalidRequest(format!(
            "conversations have no {what}"
        )));
    };
    let workspace = WorkspaceId::from_uuid(workspace);
    standing::ensure_may(conn, actor, workspace, power).await?;
    Ok(Managed {
        workspace,
        public: kind == "public",
    })
}

/// Who can see `channel` of `workspace`: the workspace's members if it's `public`, else
/// its members.
pub(crate) async fn audience(
    conn: &mut PgConnection,
    channel: ChannelId,
    workspace: WorkspaceId,
    public: bool,
) -> Result<Vec<UserId>, AppError> {
    if public {
        return workspaces::member_ids(conn, workspace).await;
    }
    Ok(
        sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM channel_members WHERE channel_id = $1")
            .bind(channel.as_uuid())
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .map(UserId::from_uuid)
            .collect(),
    )
}

/// Set `channel`'s slow mode to `seconds` between one person's posts (0 turns it off) as
/// `actor`, who needs `SetSlowMode`; audited. Returns who can see the channel, to tell
/// them.
pub async fn set_slow_mode(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    seconds: u32,
) -> Result<Vec<UserId>, AppError> {
    if seconds != 0 && !(SLOW_MODE_MIN_S..=SLOW_MODE_MAX_S).contains(&seconds) {
        return Err(AppError::InvalidRequest(format!(
            "slow mode is off (0) or {SLOW_MODE_MIN_S} to {SLOW_MODE_MAX_S} seconds"
        )));
    }
    let mut tx = pool.begin().await?;
    let m = managed(&mut tx, actor, channel, "slow mode", Power::SetSlowMode).await?;
    let changed =
        sqlx::query("UPDATE channels SET slow_mode_s = $2 WHERE id = $1 AND slow_mode_s <> $2")
            .bind(channel.as_uuid())
            .bind(i32::try_from(seconds).unwrap_or(i32::MAX))
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
    if changed {
        let detail = match seconds {
            0 => "off".to_owned(),
            s => format!("{s} s"),
        };
        crate::moderation::record_in_channel(
            &mut tx,
            m.workspace,
            actor,
            AuditAction::SlowModeChanged,
            None,
            &detail,
            channel,
        )
        .await?;
    }
    let can_see = audience(&mut tx, channel, m.workspace, m.public).await?;
    tx.commit().await?;
    Ok(can_see)
}

/// Set `channel`'s topic as `actor` ('' clears it). Returns who can see the channel,
/// to tell them.
pub async fn set_topic(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    topic: &str,
) -> Result<Vec<UserId>, AppError> {
    let topic = parse(topic)?;
    let mut tx = pool.begin().await?;
    let m = managed(&mut tx, actor, channel, "topic", Power::ManageChannels).await?;
    sqlx::query("UPDATE channels SET topic = $2 WHERE id = $1")
        .bind(channel.as_uuid())
        .bind(topic)
        .execute(&mut *tx)
        .await?;
    let can_see = audience(&mut tx, channel, m.workspace, m.public).await?;
    tx.commit().await?;
    Ok(can_see)
}

/// Rename `channel` as `actor`; the name must be free in its workspace. Returns who can
/// see the channel, to tell them.
pub async fn rename(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    name: &ChannelName,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    let m = managed(&mut tx, actor, channel, "name", Power::ManageChannels).await?;
    set_name(&mut tx, channel, name).await?;
    let can_see = audience(&mut tx, channel, m.workspace, m.public).await?;
    tx.commit().await?;
    Ok(can_see)
}

/// Store `channel`'s new name; it must be free in its workspace, unless it's a temporary
/// room. The caller has checked that it may change.
pub(crate) async fn set_name(
    conn: &mut PgConnection,
    channel: ChannelId,
    name: &ChannelName,
) -> Result<(), AppError> {
    let done = sqlx::query("UPDATE channels SET name = $2 WHERE id = $1")
        .bind(channel.as_uuid())
        .bind(name.as_str())
        .execute(conn)
        .await
        .map_err(|e| match db::is_unique_violation(&e) {
            true => AppError::NameTaken,
            false => e.into(),
        })?;
    match done.rows_affected() {
        0 => Err(AppError::NotFound),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_is_one_trimmed_line() {
        assert_eq!(parse("  hi  ").unwrap(), "hi");
        assert_eq!(parse("").unwrap(), "");
        assert!(parse("a\nb").is_err());
        assert!(parse("a\tb").is_err());
        assert!(parse(&"é".repeat(250)).is_ok(), "characters, not bytes");
        assert!(parse(&"é".repeat(251)).is_err());
    }
}
