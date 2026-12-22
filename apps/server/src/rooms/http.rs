//! `/v1/workspaces/{id}/rooms`, `/v1/workspaces/{id}/room-settings` and `/v1/rooms/…`
//! (`rooms.v1`). Apps without it are answered as on an unknown route.

use std::time::Instant;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, ChannelName, WorkspaceId};
use yapp_protocol::http::{RateLimitKind, RenameChannelRequest};
use yapp_protocol::rooms::{
    RoomSettingsDto, StartRoomRequest, StartRoomResponse, UpdateRoomSettingsRequest,
};

use super::ending;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, parse_id};

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.rooms {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `POST /v1/workspaces/{id}/rooms`: a room to join, yours from before if you have one.
pub async fn start(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<StartRoomRequest>, JsonRejection>,
) -> Result<Json<StartRoomResponse>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Rooms, me)?;
    // Taken before the change: the hub won't let it undo a loss of access after it.
    let as_of = Instant::now();
    let started = super::start(&state.pool, me, workspace, req.private).await?;
    if !started.told.is_empty() {
        state.access_grew(&started.told, &[started.channel.id], as_of);
    }
    Ok(Json(StartRoomResponse {
        channel: started.channel,
    }))
}

/// `PUT /v1/rooms/{channel}/name`.
pub async fn rename(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
    body: Result<Json<RenameChannelRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let name =
        ChannelName::parse(&req.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit(RateLimitKind::Rooms, session.user.id)?;
    let can_see = super::rename(&state.pool, session.user.id, channel, &name).await?;
    state.directory_changed(&can_see);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/rooms/{channel}`.
pub async fn end(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    ending::end(&state, session.user.id, channel).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/workspaces/{id}/room-settings`.
pub async fn settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
) -> Result<Json<RoomSettingsDto>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let now = super::settings(&state.pool, session.user.id, workspace).await?;
    Ok(Json(now))
}

/// `PUT /v1/workspaces/{id}/room-settings`.
pub async fn set_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<UpdateRoomSettingsRequest>, JsonRejection>,
) -> Result<Json<RoomSettingsDto>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let new = RoomSettingsDto {
        who: req.who,
        max_open: req.max_open,
    };
    let members = super::set_settings(&state.pool, session.user.id, workspace, new).await?;
    // Whether each may make one is in their workspace list.
    state.directory_changed(&members);
    Ok(Json(new))
}
