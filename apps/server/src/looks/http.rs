//! HTTP handlers for how a workspace looks and what it's called.

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use yapp_domain::{LookPictureId, WorkspaceId, WorkspaceName};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::look::{
    LookPageDto, LookPictureDto, PutLookBackRequest, RenameWorkspaceRequest, SetLookRequest,
};

use super::{Place, pictures};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id, require_instance_admin};
use crate::workspaces;

/// `GET /v1/workspaces/{id}/look`.
pub async fn look(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<LookPageDto>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let page = super::read(&state.pool, session.user.id, workspace).await?;
    Ok(Json(page))
}

/// `PUT /v1/workspaces/{id}/look`.
pub async fn set_look(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<SetLookRequest>, JsonRejection>,
) -> Result<Json<LookPageDto>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move {
        let changed = super::change(&state.pool, actor, workspace, req.look, req.version).await?;
        pictures::delete_files(&state.objects, &changed.unused).await;
        if changed.page.version != req.version {
            tell_members(&state, workspace).await;
        }
        Ok(Json(changed.page))
    })
    .await
}

/// `POST /v1/workspaces/{id}/look/put-back`.
pub async fn put_look_back(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<PutLookBackRequest>, JsonRejection>,
) -> Result<Json<LookPageDto>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move {
        let page = super::put_back(&state.pool, actor, workspace, req.version).await?;
        tell_members(&state, workspace).await;
        Ok(Json(page))
    })
    .await
}

/// `POST /v1/workspaces/{id}/look/icon-picture`.
pub async fn send_icon(
    state: State<AppState>,
    session: AuthedSession,
    workspace: Path<String>,
    body: Body,
) -> Result<Json<LookPictureDto>, AppError> {
    take_in(state, session, workspace, Place::Icon, body).await
}

/// `POST /v1/workspaces/{id}/look/banner-picture`.
pub async fn send_banner(
    state: State<AppState>,
    session: AuthedSession,
    workspace: Path<String>,
    body: Body,
) -> Result<Json<LookPictureDto>, AppError> {
    take_in(state, session, workspace, Place::Banner, body).await
}

async fn take_in(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    place: Place,
    body: Body,
) -> Result<Json<LookPictureDto>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    state.limit(RateLimitKind::Uploads, session.user.id)?;
    let taken = pictures::take_in(&state, session.user.id, workspace, place, body).await?;
    Ok(Json(taken))
}

/// `GET /v1/look-pictures/{id}`.
pub async fn picture(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<(HeaderMap, Body), AppError> {
    let id = parse_id::<LookPictureId>(&id)?;
    pictures::send(&state, session.user.id, id).await
}

/// `PUT /v1/workspaces/{id}/name`.
pub async fn rename(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<RenameWorkspaceRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let name =
        WorkspaceName::parse(&req.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move {
        if super::rename(&state.pool, actor, workspace, &name).await? {
            tell_members(&state, workspace).await;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/admin/workspaces/{id}/look-lock`.
pub async fn allow_look(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<StatusCode, AppError> {
    require_instance_admin(&state, &session).await?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    super::allow(&state.pool, workspace).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The look and the name are in the workspace list: its members' apps ask for it again.
/// The change is made already, so failing to say so is only logged; they hear of it when
/// they next connect.
pub(crate) async fn tell_members(state: &AppState, workspace: WorkspaceId) {
    let members = match state.pool.acquire().await {
        Ok(mut conn) => workspaces::member_ids(&mut conn, workspace).await,
        Err(e) => Err(e.into()),
    };
    match members {
        Ok(members) => state.directory_changed(&members),
        Err(e) => tracing::warn!(error = %e, %workspace, "telling of a new look failed"),
    }
}
