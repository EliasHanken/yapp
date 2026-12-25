//! HTTP handlers for hosting voice (`voice.host.v1`) and for taking a seat back after a
//! restart (`voice.reclaim.v1`). An app that doesn't name the feature is answered as on an
//! unknown route.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::http::{JoinVoiceResponse, RateLimitKind, ReclaimVoiceRequest};
use yapp_protocol::voice_host::{
    MovePeopleRequest, MovePeopleResponse, VoiceMuteRequest, VoiceSettingsRequest,
};

use super::{host, mutes, restart};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// The app speaks `voice.host.v1`.
fn known_to(features: ClientFeatures) -> Result<(), AppError> {
    match features.voice_host {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `PUT /v1/channels/{id}/voice/reclaim` (`voice.reclaim.v1`).
pub async fn reclaim(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
    body: Result<Json<ReclaimVoiceRequest>, JsonRejection>,
) -> Result<Json<JoinVoiceResponse>, AppError> {
    if !features.voice_reclaim {
        return Err(AppError::UnknownEndpoint);
    }
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let (user, device) = (session.user.id, session.session_id);
        let back = restart::reclaim(&state, user, device, channel, req, features).await?;
        Ok(Json(back))
    })
    .await
}

/// `POST /v1/channels/{from}/voice/move`.
pub async fn move_people(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(from): Path<String>,
    body: Result<Json<MovePeopleRequest>, JsonRejection>,
) -> Result<Json<MovePeopleResponse>, AppError> {
    known_to(features)?;
    let from = parse_id::<ChannelId>(&from)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let people = host::move_people(&state, session.user.id, from, req).await?;
        Ok(Json(MovePeopleResponse { people }))
    })
    .await
}

/// `DELETE /v1/channels/{id}/voice/{user}`.
pub async fn disconnect(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((room, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let room = parse_id::<ChannelId>(&room)?;
    let user = parse_id::<UserId>(&user)?;
    to_the_end(async move {
        host::disconnect(&state, session.user.id, room, user).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `PUT /v1/workspaces/{id}/voice-mutes/{user}`.
pub async fn mute(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, user)): Path<(String, String)>,
    body: Result<Json<VoiceMuteRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let user = parse_id::<UserId>(&user)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let me = session.user.id;
        state.limit(RateLimitKind::VoiceHost, me)?;
        mutes::set(&state.pool, me, workspace, user, req.minutes).await?;
        super::recheck(&state, &[user]).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/workspaces/{id}/voice-mutes/{user}`.
pub async fn unmute(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let user = parse_id::<UserId>(&user)?;
    to_the_end(async move {
        let me = session.user.id;
        state.limit(RateLimitKind::VoiceHost, me)?;
        mutes::lift(&state.pool, me, workspace, user).await?;
        super::give_back(&state, &[user]).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `PUT /v1/workspaces/{id}/voice-settings`.
pub async fn set_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<VoiceSettingsRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let me = session.user.id;
        // Taken before the change: the hub won't let it undo a loss of access after it.
        let as_of = std::time::Instant::now();
        let changed =
            crate::roles::let_everyone_move(&state.pool, me, workspace, req.everyone_moves).await?;
        changed.moved.take_hold(&state, as_of).await;
        // It's in the workspace list.
        state.directory_changed(&changed.people);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
