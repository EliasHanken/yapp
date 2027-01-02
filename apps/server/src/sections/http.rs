//! `/v1/workspaces/{id}/sections`, `/v1/sections/…` and `/v1/channels/{id}/place`
//! (`sections.v1`), and `/v1/workspaces/{id}/arrangement` (`sections.arrange.v1`). Apps without it are answered as on an unknown route.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, SectionId, SectionName, UserId, WorkspaceId};
use yapp_protocol::sections::{
    ArrangeRequest, PlaceChannelRequest, PlaceSectionRequest, SectionDto, SectionNameRequest,
};

use super::arranging;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, parse_id};

/// What an [`ArrangeRequest`] may take: the largest workspace is a tenth of it.
pub const MAX_ARRANGE_BYTES: usize = 512 * 1024;

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.sections {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

fn parse_name(name: &str) -> Result<SectionName, AppError> {
    SectionName::parse(name).map_err(|e| AppError::InvalidRequest(e.to_string()))
}

/// Tell those whose list changed, if anyone's did.
fn done(state: &AppState, told: &[UserId]) -> StatusCode {
    if !told.is_empty() {
        state.directory_changed(told);
    }
    StatusCode::NO_CONTENT
}

/// `POST /v1/workspaces/{id}/sections`.
pub async fn create(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<SectionNameRequest>, JsonRejection>,
) -> Result<Json<SectionDto>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let name = parse_name(&req.name)?;
    state.limit_change(session.user.id)?;
    let (section, told) = super::create(&state.pool, session.user.id, workspace, &name).await?;
    done(&state, &told);
    Ok(Json(section))
}

/// `PUT /v1/sections/{id}/name`.
pub async fn rename(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(section): Path<String>,
    body: Result<Json<SectionNameRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let section = parse_id::<SectionId>(&section)?;
    let Json(req) = body.map_err(json_error)?;
    let name = parse_name(&req.name)?;
    state.limit_change(session.user.id)?;
    let told = super::rename(&state.pool, session.user.id, section, &name).await?;
    Ok(done(&state, &told))
}

/// `DELETE /v1/sections/{id}`.
pub async fn delete(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(section): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let section = parse_id::<SectionId>(&section)?;
    state.limit_change(session.user.id)?;
    let told = super::delete(&state.pool, session.user.id, section).await?;
    Ok(done(&state, &told))
}

/// `PUT /v1/sections/{id}/place`.
pub async fn place(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(section): Path<String>,
    body: Result<Json<PlaceSectionRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let section = parse_id::<SectionId>(&section)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    let told = super::place(&state.pool, session.user.id, section, req.before).await?;
    Ok(done(&state, &told))
}

/// `PUT /v1/channels/{id}/place`.
pub async fn place_channel(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
    body: Result<Json<PlaceChannelRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    let (me, section) = (session.user.id, req.section);
    let told = super::place_channel(&state.pool, me, channel, section, req.before).await?;
    Ok(done(&state, &told))
}

/// `PUT /v1/workspaces/{id}/arrangement`.
pub async fn arrange(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<ArrangeRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    if !features.arranges {
        return Err(AppError::UnknownEndpoint);
    }
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    arranging::ensure_fits(&req)?;
    state.limit_change(session.user.id)?;
    let told = arranging::save(&state.pool, session.user.id, workspace, &req).await?;
    Ok(done(&state, &told))
}
