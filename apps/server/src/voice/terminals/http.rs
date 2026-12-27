//! HTTP handlers for terminals shared in calls (`terminal.v1`). An app that doesn't name
//! the feature is answered as on an unknown route.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{TerminalId, UserId};
use yapp_protocol::terminal::{RemoveWatcherRequest, TerminalShareDto, WatchTerminalRequest};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// The app speaks `terminal.v1`.
fn known_to(features: ClientFeatures) -> Result<(), AppError> {
    match features.terminals {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `PUT /v1/voice/terminal`.
pub async fn share(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<TerminalShareDto>, AppError> {
    known_to(features)?;
    // Given up on midway, a share the media server never confirmed would stay.
    to_the_end(async move {
        let share = super::share(&state, session.user.id, session.session_id).await?;
        Ok(Json(share))
    })
    .await
}

/// `PUT /v1/voice/terminal/shares/{share}`.
pub async fn go_on(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(share): Path<String>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let share = parse_id::<TerminalId>(&share)?;
    to_the_end(async move {
        super::go_on(&state, session.user.id, session.session_id, share).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/voice/terminal`.
pub async fn stop(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    super::stop(&state, session.user.id, session.session_id);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/voice/terminal/watching`.
pub async fn watch(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<WatchTerminalRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let Json(req) = body.map_err(json_error)?;
    super::watch(&state, session.user.id, session.session_id, req.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/terminal/watching`.
pub async fn unwatch(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<WatchTerminalRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let Json(req) = body.map_err(json_error)?;
    let hub = &state.hub;
    hub.unwatch_terminal(session.user.id, session.session_id, req.user_id);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/terminal/watchers`.
pub async fn remove_watcher(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<RemoveWatcherRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let Json(req) = body.map_err(json_error)?;
    super::remove_watcher(&state, session.user.id, session.session_id, req.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// Apps from before `terminal.watching.v1` name the person in the address. These go once no
// supported app needs them.

/// `PUT /v1/voice/terminal/{user}/watch`.
pub async fn watch_by_address(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(sharer): Path<String>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let sharer = parse_id::<UserId>(&sharer)?;
    super::watch(&state, session.user.id, session.session_id, sharer).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/terminal/{user}/watch`.
pub async fn unwatch_by_address(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(sharer): Path<String>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let sharer = parse_id::<UserId>(&sharer)?;
    let hub = &state.hub;
    hub.unwatch_terminal(session.user.id, session.session_id, sharer);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/terminal/watchers/{user}`.
pub async fn remove_watcher_by_address(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(watcher): Path<String>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let watcher = parse_id::<UserId>(&watcher)?;
    super::remove_watcher(&state, session.user.id, session.session_id, watcher).await?;
    Ok(StatusCode::NO_CONTENT)
}
