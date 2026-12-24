//! HTTP handlers for side talk (`voice.aside.v1`). An app that doesn't name the feature is
//! answered as on an unknown route.

use std::convert::Infallible;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use yapp_protocol::aside::{
    AsideRequest, AsideSettingsDto, AsideTalkingRequest, UpdateAsideSettingsRequest,
};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::json_error;

/// The app speaks `voice.aside.v1`.
fn known_to(features: ClientFeatures) -> Result<(), AppError> {
    match features.asides {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// A request's turn ([`crate::hub::Hub::aside_turn`]). A handler takes it first: signing in
/// is read from the database too, and requests could pass each other there.
pub struct Turn(u64);

impl FromRequestParts<AppState> for Turn {
    type Rejection = Infallible;

    async fn from_request_parts(_: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        Ok(Turn(state.hub.aside_turn()))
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
