//! Asking a bot aloud in a call (`voice.ask.v1`, T174): showing others that someone speaks to a
//! bot and not to the call. Nothing of what's said comes here. The words go as an ordinary
//! message, by the ways and with the rights of one. An app that doesn't name the feature is
//! answered as on an unknown route.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::ask::AskRequest;
use yapp_protocol::http::RateLimitKind;

use super::rights;
use super::turn::{OVERTAKEN, Turn};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::authz;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::json_error;

/// The app speaks `voice.ask.v1`.
fn known_to(features: ClientFeatures) -> Result<(), AppError> {
    match features.ask {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `PUT /v1/voice/ask`.
pub async fn begin(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<AskRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let Json(req) = body.map_err(json_error)?;
    let user = session.user.id;
    state.limit(RateLimitKind::Asides, user)?;
    let channel = seat(&state, user, session.session_id)?;
    if !rights::seated(&state, user, channel).await?.speak {
        return Err(rights::why_silent(&state, user, channel).await);
    }
    if !is_a_bot_there(&state, req.to, channel).await? {
        return Err(AppError::NotFound);
    }
    let shown = (state.hub).ask(user, session.session_id, channel, turn, Some(req.to));
    if !shown {
        // The seat may have ended while that was looked up.
        seat(&state, user, session.session_id)?;
        return Err(OVERTAKEN);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/ask`. Never limited: a mark that can't be taken back would say something
/// untrue.
pub async fn end(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let user = session.user.id;
    if let Ok(channel) = seat(&state, user, session.session_id) {
        (state.hub).ask(user, session.session_id, channel, turn, None);
    }
    Ok(StatusCode::NO_CONTENT)
}

fn seat(state: &AppState, user: UserId, session: SessionId) -> Result<ChannelId, AppError> {
    (state.hub.voice_seat_here(user, session)).ok_or(AppError::NotFound)
}

/// Whether `to` is a bot that reads `channel`. Anyone else is answered the same, so the answer
/// tells nothing of who there is.
async fn is_a_bot_there(
    state: &AppState,
    to: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    let mut conn = state.pool.acquire().await?;
    let is_bot = crate::apps::is_bot(&mut conn, to).await?;
    Ok(is_bot && authz::can_read(&mut conn, to, channel).await?)
}
