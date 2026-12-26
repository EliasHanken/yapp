//! HTTP handlers for side talk (`voice.aside.v1`). An app that doesn't name the feature is
//! answered as on an unknown route.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use yapp_protocol::aside::{
    AsideRequest, AsideSettingsDto, AsideTalkingRequest, UpdateAsideSettingsRequest,
};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::json_error;
use crate::voice::turn::Turn;

/// The app speaks `voice.aside.v1`.
fn known_to(features: ClientFeatures) -> Result<(), AppError> {
    match features.asides {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `PUT /v1/voice/aside`.
pub async fn choose(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<AsideRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let Json(req) = body.map_err(json_error)?;
    // Given up on midway, someone who turned it off meanwhile would stay chosen.
    to_the_end(async move {
        super::choose(&state, session.user.id, session.session_id, turn, &req.to).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/voice/aside`. Fine if nobody was chosen.
pub async fn end(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    state
        .hub
        .end_aside(session.user.id, session.session_id, turn);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/voice/aside/talking`.
pub async fn talking(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<AsideTalkingRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let Json(req) = body.map_err(json_error)?;
    super::talk(&state, session.user.id, session.session_id, turn, req.on)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/account/aside-settings`.
pub async fn settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<AsideSettingsDto>, AppError> {
    known_to(features)?;
    let reachable = super::reachable(&state.pool, session.user.id).await?;
    Ok(Json(AsideSettingsDto { reachable }))
}

/// `PUT /v1/account/aside-settings`.
pub async fn set_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<UpdateAsideSettingsRequest>, JsonRejection>,
) -> Result<Json<AsideSettingsDto>, AppError> {
    known_to(features)?;
    let Json(req) = body.map_err(json_error)?;
    // Given up on midway, whoever talks to them would go on.
    to_the_end(async move {
        super::set_reachable(&state, session.user.id, req.reachable).await?;
        Ok(Json(AsideSettingsDto {
            reachable: req.reachable,
        }))
    })
    .await
}
