//! Channel topics: one short line under a workspace channel's name, set by its owners
//! and admins. Conversations have none.

use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::{ChannelId, UserId, WorkspaceId};

use crate::authz;
use crate::error::AppError;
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

/// Set `channel`'s topic as `actor` ('' clears it). Returns who can see the channel,
/// to tell them.
pub async fn set(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    topic: &str,
) -> Result<Vec<UserId>, AppError> {
    let topic = parse(topic)?;
    let mut tx = pool.begin().await?;
    if !authz::can_read(&mut tx, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    let (workspace, kind): (Option<Uuid>, String) =
        sqlx::query_as("SELECT workspace_id, kind FROM channels WHERE id = $1")
            .bind(channel.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    let Some(workspace) = workspace.filter(|_| kind != "direct") else {
        return Err(AppError::InvalidRequest(
            "conversations have no topic".into(),
        ));
    };
    let workspace = WorkspaceId::from_uuid(workspace);
    let role = workspaces::role_of(&mut tx, actor, workspace).await?;
    if !role.is_some_and(|r| r.manages_channels()) {
        return Err(AppError::Forbidden);
    }
    sqlx::query("UPDATE channels SET topic = $2 WHERE id = $1")
        .bind(channel.as_uuid())
        .bind(topic)
        .execute(&mut *tx)
        .await?;
    let can_see = if kind == "public" {
        workspaces::member_ids(&mut tx, workspace).await?
    } else {
        sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM channel_members WHERE channel_id = $1")
            .bind(channel.as_uuid())
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .map(UserId::from_uuid)
            .collect()
    };
    tx.commit().await?;
    Ok(can_see)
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
