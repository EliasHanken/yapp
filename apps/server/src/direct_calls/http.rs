//! `/v1/account/direct-settings` and `POST /v1/calls/{conversation}/signal`: who your
//! calls may connect to directly, and a signal for the other device in your call. Each
//! acts for the session's own person and device only. Apps without `calls.direct.v1`
//! are answered as on an unknown route.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::ChannelId;
use yapp_protocol::direct_calls::{
    CallSignalRequest, DirectSettingsDto, UpdateDirectSettingsRequest,
};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, parse_id};

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.direct_calls {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `GET /v1/account/direct-settings`.
pub async fn settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<DirectSettingsDto>, AppError> {
    require(features)?;
    let connections = super::connections(&state.pool, session.user.id).await?;
    Ok(Json(DirectSettingsDto { connections }))
}

/// `PUT /v1/account/direct-settings`.
pub async fn set_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<UpdateDirectSettingsRequest>, JsonRejection>,
) -> Result<Json<DirectSettingsDto>, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    super::set_connections(&state.pool, session.user.id, req.connections).await?;
    Ok(Json(DirectSettingsDto {
        connections: req.connections,
    }))
}

/// `POST /v1/calls/{conversation}/signal`: from the device holding your seat in that
/// conversation's call, to the device holding the other.
pub async fn signal(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(conversation): Path<String>,
    body: Result<Json<CallSignalRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&conversation)?;
    let Json(req) = body.map_err(json_error)?;
    super::signal(&state, session.user.id, session.session_id, channel, req).await?;
    Ok(StatusCode::NO_CONTENT)
}
