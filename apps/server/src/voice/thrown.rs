//! `POST /v1/voice/reaction`: a reaction thrown at a spot in the call someone is in
//! ([`yapp_protocol::thrown`]).

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::thrown::{ReactionThrownDto, ThrowReactionRequest};

use super::rights;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::json_error;
use crate::hub::ThrowRefused;

/// Whoever may speak in the call may, also while they have muted themselves. What they may do
/// there is what their seat is held to (`rights.rs`): it's not read again for each of five a
/// second.
pub async fn throw(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<ThrowReactionRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    if !features.thrown {
        return Err(AppError::UnknownEndpoint);
    }
    let Json(req) = body.map_err(json_error)?;
    let user = session.user.id;
    state.limit(RateLimitKind::CallReactions, user)?;
    if !req.spot.is_in() {
        return Err(AppError::InvalidRequest(
            "the spot isn't in the picture".into(),
        ));
    }
    if req.emoji.custom_name().is_some() {
        return Err(AppError::InvalidRequest(
            "only a standard emoji can be thrown".into(),
        ));
    }
    let room = (state.hub)
        .voice_seat_here(user, session.session_id)
        .ok_or(AppError::NotFound)?;
    let thrown = ReactionThrownDto {
        channel_id: room,
        by: user,
        user_id: req.user_id,
        at: req.at,
        spot: req.spot,
        emoji: req.emoji,
    };
    match state.hub.throw_reaction(session.session_id, thrown) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(ThrowRefused::NotThere) => Err(AppError::NotFound),
        Err(ThrowRefused::MayNotSpeak) => Err(rights::why_silent(&state, user, room).await),
    }
}
