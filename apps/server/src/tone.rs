//! A workspace's tone (`tone.v1`): Focus, Mixed or Play, chosen by its owner and admins.
//! It changes how things are shown and nothing anyone may do, so it isn't in the
//! moderation log.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sqlx::PgPool;
use yapp_domain::{Power, Tone, UserId, WorkspaceId};
use yapp_protocol::http::SetToneRequest;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id};
use crate::{standing, workspaces};

/// Set `workspace`'s tone as `actor`. Returns whom to tell: its members, or nobody when it
/// was so already.
async fn set(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    tone: Tone,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageSettings).await?;
    let changed = sqlx::query("UPDATE workspaces SET tone = $2 WHERE id = $1 AND tone <> $2")
        .bind(workspace.as_uuid())
        .bind(tone.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    let members = match changed {
        true => workspaces::member_ids(&mut tx, workspace).await?,
        false => Vec::new(),
    };
    tx.commit().await?;
    Ok(members)
}

/// `PUT /v1/workspaces/{id}/tone`.
pub async fn set_tone(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<SetToneRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    let members = set(&state.pool, session.user.id, workspace, req.tone).await?;
    // It's in the workspace list.
    state.directory_changed(&members);
    Ok(StatusCode::NO_CONTENT)
}
