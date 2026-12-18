//! HTTP handlers for reminders: set, list and clear, each only ever the caller's own.
//! Every change goes to the caller's devices as `reminders.changed`.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::reminders::{ReminderDto, RemindersResponse, SetReminderRequest};

use super::store;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, parse_id};
use crate::hub::Audience;

/// `PUT /v1/channels/{id}/messages/{message_id}/reminder`.
pub async fn set_reminder(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, message)): Path<(String, String)>,
    body: Result<Json<SetReminderRequest>, JsonRejection>,
) -> Result<Json<ReminderDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let Json(req) = body.map_err(json_error)?;
    let at = store::remind_at(req.remind_at)?;
    let owner = session.user.id;
    store::set(
        &state.pool,
        owner,
        channel,
        message,
        at,
        req.only_if_no_reply,
    )
    .await?;
    announce(&state, owner);
    // Readable a moment ago; gone only if it was deleted or access went since.
    let set = store::list(&state.pool, owner, features, Some(message)).await?;
    set.into_iter().next().map(Json).ok_or(AppError::NotFound)
}

/// `DELETE /v1/channels/{id}/messages/{message_id}/reminder`: done, or not wanted.
/// Clearing one that isn't there is fine.
pub async fn clear_reminder(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    if store::clear(&state.pool, session.user.id, message).await? {
        announce(&state, session.user.id);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/reminders`: yours, due ones first.
pub async fn list_reminders(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<RemindersResponse>, AppError> {
    let reminders = store::list(&state.pool, session.user.id, features, None).await?;
    Ok(Json(RemindersResponse { reminders }))
}

/// Tell `owner`'s devices that speak reminders that their list changed. The frame says
/// nothing else: each device reads the list as its app may be sent it.
pub(super) fn announce(state: &AppState, owner: UserId) {
    let frame = ServerFrame::RemindersChanged;
    state
        .hub
        .send_to_user_as(owner, &frame, Audience::Reminders);
}
