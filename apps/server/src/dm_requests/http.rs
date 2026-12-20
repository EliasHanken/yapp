//! `/v1/account/dm-settings` and `/v1/dms/requests`, `/v1/dms/{id}/accept`,
//! `/v1/dms/{id}/ignore`: who can message you, and your message requests. Each acts on
//! the session's own person only. Apps without `dm_requests.v1` are answered as on an
//! unknown route.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::ChannelId;
use yapp_protocol::dm_requests::{DmRequestsResponse, DmSettingsDto, UpdateDmSettingsRequest};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, parse_id};

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.dm_requests {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `GET /v1/account/dm-settings`.
pub async fn settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<DmSettingsDto>, AppError> {
    require(features)?;
    let from = super::dm_from(&state.pool, session.user.id).await?;
    Ok(Json(DmSettingsDto { from }))
}

/// `PUT /v1/account/dm-settings`.
pub async fn set_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<UpdateDmSettingsRequest>, JsonRejection>,
) -> Result<Json<DmSettingsDto>, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    super::set_dm_from(&state.pool, session.user.id, req.from).await?;
    Ok(Json(DmSettingsDto { from: req.from }))
}

/// `GET /v1/dms/requests`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<DmRequestsResponse>, AppError> {
    require(features)?;
    let requests = super::list(&state.pool, session.user.id).await?;
    Ok(Json(DmRequestsResponse { requests }))
}

/// `POST /v1/dms/{id}/accept`: the conversation appears on every device of yours, with
/// its history.
pub async fn accept(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&id)?;
    let me = session.user.id;
    // Taken before the change: the hub won't let it undo a loss of access after it.
    let as_of = std::time::Instant::now();
    super::accept(&state.pool, me, channel).await?;
    state.access_grew(&[me], &[channel], as_of);
    super::requests_changed(&state, &[me]);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/dms/{id}/ignore`.
pub async fn ignore(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&id)?;
    super::ignore(&state.pool, session.user.id, channel).await?;
    super::requests_changed(&state, &[session.user.id]);
    Ok(StatusCode::NO_CONTENT)
}
