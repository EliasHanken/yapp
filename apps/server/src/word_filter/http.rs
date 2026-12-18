//! HTTP handlers for the word filter and held messages. Checks and audits are in
//! [`super`] and [`super::held`]; these tell whoever needs to know.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{Power, Role, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::peace::{
    AddWordFilterRequest, FilterNoteRequest, HeldResponse, WordFilterEntryDto, WordFilterResponse,
};

use super::held;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id};
use crate::hub::Audience;

/// `GET /v1/workspaces/{id}/word-filter`.
pub async fn word_filter(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<WordFilterResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let mut conn = state.pool.acquire().await?;
    Ok(Json(
        super::list(&mut conn, session.user.id, workspace).await?,
    ))
}

/// `POST /v1/workspaces/{id}/word-filter`.
pub async fn add_word(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<AddWordFilterRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<WordFilterEntryDto>), AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let mut tx = state.pool.begin().await?;
    let entry = super::add(
        &mut tx,
        session.user.id,
        workspace,
        &req.pattern,
        req.action,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(entry)))
}

/// `DELETE /v1/workspaces/{id}/word-filter/{entry}`.
pub async fn remove_word(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, entry)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let entry = parse_id::<yapp_domain::WordFilterEntryId>(&entry)?;
    let mut tx = state.pool.begin().await?;
    super::remove(&mut tx, session.user.id, workspace, entry).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/workspaces/{id}/word-filter/note`.
pub async fn set_note(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<FilterNoteRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let mut tx = state.pool.begin().await?;
    super::set_note(&mut tx, session.user.id, workspace, &req.note).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/workspaces/{id}/held`.
pub async fn held(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<HeldResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let held = held::list(&state.pool, session.user.id, workspace).await?;
    Ok(Json(HeldResponse { held }))
}

/// `POST /v1/held/{id}/release`.
pub async fn release(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<yapp_domain::HeldMessageId>(&id)?;
    let (workspace, channel, posted) = held::release(&state.pool, session.user.id, id).await?;
    state.events_queued();
    crate::chat::publish_post(&state, channel, &posted);
    held_changed(&state, workspace).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/held/{id}`.
pub async fn delete(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<yapp_domain::HeldMessageId>(&id)?;
    let workspace = held::delete(&state.pool, session.user.id, id).await?;
    held_changed(&state, workspace).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// [`held_changed`] for the workspace `channel` is in, from where only the channel is
/// at hand; best effort, in the background.
pub(crate) fn held_changed_soon(state: &AppState, channel: yapp_domain::ChannelId) {
    let state = state.clone();
    tokio::spawn(async move {
        let workspace: Result<Option<uuid::Uuid>, _> =
            sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1")
                .bind(channel.as_uuid())
                .fetch_one(&state.pool)
                .await;
        if let Ok(Some(ws)) = workspace
            && let Err(e) = held_changed(&state, WorkspaceId::from_uuid(ws)).await
        {
            tracing::warn!(error = %e, "telling moderators of a held message failed");
        }
    });
}

/// Tell those who work on held messages in `workspace` (on `moderation.v1`) that the
/// list changed: ask again.
pub(crate) async fn held_changed(state: &AppState, workspace: WorkspaceId) -> Result<(), AppError> {
    let members: Vec<(uuid::Uuid, String)> =
        sqlx::query_as("SELECT user_id, role FROM memberships WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_all(&state.pool)
            .await?;
    let frame = ServerFrame::HeldChanged {
        workspace_id: workspace,
    };
    for (user, role) in members {
        if Role::parse(&role).is_some_and(|r| r.may(Power::WorkReports)) {
            state
                .hub
                .send_to_user_as(UserId::from_uuid(user), &frame, Audience::Moderation);
        }
    }
    Ok(())
}
