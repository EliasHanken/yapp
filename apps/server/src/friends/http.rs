//! `/v1/friends`, `/v1/friends/requests…` and `/v1/account/friend-settings`: your
//! friends, your friend requests, and who can send you one. Each acts on the session's
//! own person only. Apps without `friends.v1` are answered as on an unknown route.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{FriendRequestId, UserId};
use yapp_protocol::friends::{
    FriendSettingsDto, FriendsResponse, SendFriendRequest, SendFriendRequestResponse,
    UpdateFriendSettingsRequest,
};
use yapp_protocol::http::RateLimitKind;

use super::Target;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, parse_id};

pub(super) fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.friends {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `GET /v1/friends`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<FriendsResponse>, AppError> {
    require(features)?;
    Ok(Json(super::list(&state.pool, session.user.id).await?))
}

/// `POST /v1/friends/requests`.
pub async fn send(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<SendFriendRequest>, JsonRejection>,
) -> Result<Json<SendFriendRequestResponse>, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    let target = match (req.username.as_deref(), req.user_id) {
        (Some(name), None) => Target::Username(name.trim()),
        (None, Some(id)) => Target::User(id),
        _ => {
            return Err(AppError::InvalidRequest(
                "name them by username or by id: one of them".into(),
            ));
        }
    };
    // Counted before anything is looked up, so probing names costs as much as asking.
    state.limit(RateLimitKind::FriendRequests, session.user.id)?;
    let (outcome, changed) = super::send(&state.pool, session.user.id, target).await?;
    changed.announce(&state);
    Ok(Json(SendFriendRequestResponse { outcome }))
}

/// `POST /v1/friends/requests/{user_id}/accept`.
pub async fn accept(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(from): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let from = parse_id::<UserId>(&from)?;
    super::accept(&state.pool, session.user.id, from)
        .await?
        .announce(&state);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/friends/requests/{user_id}/decline`.
pub async fn decline(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(from): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let from = parse_id::<UserId>(&from)?;
    super::decline(&state.pool, session.user.id, from)
        .await?
        .announce(&state);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/friends/requests/{request_id}`: cancel your own request.
pub async fn cancel(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(request): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let request = parse_id::<FriendRequestId>(&request)?;
    super::cancel(&state.pool, session.user.id, request)
        .await?
        .announce(&state);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/friends/{user_id}`.
pub async fn remove(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(other): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let other = parse_id::<UserId>(&other)?;
    let user = session.user.id;
    // Their call may have been direct only because they were friends.
    let ending = state.clone();
    crate::direct_calls::changing(&state, user, async move {
        let ended = super::remove(&ending.pool, user, other).await?;
        ended.announce(&ending);
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/account/friend-settings`.
pub async fn settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<FriendSettingsDto>, AppError> {
    require(features)?;
    let requests_from = super::requests_from(&state.pool, session.user.id).await?;
    Ok(Json(FriendSettingsDto { requests_from }))
}

/// `PUT /v1/account/friend-settings`.
pub async fn set_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<UpdateFriendSettingsRequest>, JsonRejection>,
) -> Result<Json<FriendSettingsDto>, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    super::set_requests_from(&state.pool, session.user.id, req.requests_from).await?;
    Ok(Json(FriendSettingsDto {
        requests_from: req.requests_from,
    }))
}
