//! HTTP handlers for who watches a shared screen in a call (`voice.company.v1`), and for
//! sharing only sound and listening (`voice.listen.v1`). An app that doesn't name the feature
//! is answered as on an unknown route.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use yapp_protocol::company::{ListenRequest, OnlySoundRequest, StopRequest, WatchRequest};
use yapp_protocol::share::ShareSlot;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::json_error;
use crate::voice::turn::Turn;

/// The app speaks the feature: `named` says so.
fn known(named: bool) -> Result<(), AppError> {
    named.then_some(()).ok_or(AppError::UnknownEndpoint)
}

/// `PUT /v1/voice/watching`.
pub async fn watch(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<WatchRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known(features.company)?;
    let Json(req) = body.map_err(json_error)?;
    super::watch(&state, session.user.id, session.session_id, turn, req)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/watching`.
pub async fn unwatch(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<WatchRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known(features.company)?;
    let Json(req) = body.map_err(json_error)?;
    let hub = &state.hub;
    hub.unwatch_share(
        session.user.id,
        session.session_id,
        req.channel_id,
        turn,
        (req.user_id, ShareSlot::of(req.second)),
    );
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/voice/only-sound`.
pub async fn share_sound(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<OnlySoundRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known(features.listening)?;
    let Json(req) = body.map_err(json_error)?;
    super::share_sound(&state, session.user.id, session.session_id, turn, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/only-sound`.
pub async fn stop_sound(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<StopRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known(features.listening)?;
    let Json(req) = body.map_err(json_error)?;
    state
        .hub
        .stop_sound(session.user.id, session.session_id, req.channel_id, turn);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/voice/listening`.
pub async fn listen(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<ListenRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known(features.listening)?;
    let Json(req) = body.map_err(json_error)?;
    super::listen(&state, session.user.id, session.session_id, turn, req)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/listening`.
pub async fn stop_listening(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<StopRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known(features.listening)?;
    let Json(req) = body.map_err(json_error)?;
    let hub = &state.hub;
    hub.stop_listening(session.user.id, session.session_id, req.channel_id, turn);
    Ok(StatusCode::NO_CONTENT)
}
