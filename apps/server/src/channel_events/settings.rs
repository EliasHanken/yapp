//! Who may make events in a workspace: its owner's and admins' choice.

use sqlx::{PgConnection, PgPool};
use yapp_domain::{EventMakers, Power, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;

use crate::error::AppError;
use crate::moderation;
use crate::standing;
use crate::workspaces;

/// `workspace`'s choice.
pub(super) async fn who_makes(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<EventMakers, AppError> {
    let who: String = sqlx::query_scalar("SELECT event_makers FROM workspaces WHERE id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(conn)
        .await?;
    // An unknown spelling can't be stored (a CHECK); this reads it as nobody.
    Ok(EventMakers::parse(&who).unwrap_or(EventMakers::Unknown))
}

/// `workspace`'s choice, for those who manage its settings.
pub(super) async fn get(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<EventMakers, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::ManageSettings).await?;
    who_makes(&mut conn, workspace).await
}

/// Set it as `actor`, who manages the workspace's settings; a change is audited. Events
/// already made stay. Its members when it changed, to tell them.
pub(super) async fn set(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    who: EventMakers,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ManageSettings).await?;
    if who_makes(&mut tx, workspace).await? == who {
        return Ok(Vec::new());
    }
    sqlx::query("UPDATE workspaces SET event_makers = $2 WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(who.as_str())
        .execute(&mut *tx)
        .await?;
    let action = AuditAction::EventSettingsChanged;
    moderation::record(&mut tx, workspace, actor, action, None, who.as_str()).await?;
    let members = workspaces::member_ids(&mut tx, workspace).await?;
    tx.commit().await?;
    Ok(members)
}
