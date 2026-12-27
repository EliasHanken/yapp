//! HTTP handlers for scheduled messages: schedule, list, change and cancel, each only
//! ever on the caller's own. Every change goes to the caller's devices as
//! `scheduled.changed`.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, ScheduledMessageId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::scheduled::{
    EditScheduledRequest, ScheduleMessageRequest, ScheduledListResponse, ScheduledMessageDto,
};

use super::store::{self, Draft};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id};

/// `POST /v1/channels/{id}/scheduled`: `201` when scheduled, `200` for the same key again.
pub async fn schedule_message(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<ScheduleMessageRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ScheduledMessageDto>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let draft = Draft {
        client_message_id: req.client_message_id,
        body: store::body(&req.body)?,
        reply_to: req.reply_to,
        thread_root: req.thread_root,
        silent: req.silent,
        send_at: store::send_at(req.send_at)?,
    };
    state.limit(RateLimitKind::Messages, session.user.id)?;
    let (created, scheduled) = store::create(&state.pool, session.user.id, channel, draft).await?;
    if !created {
        return Ok((StatusCode::OK, Json(scheduled)));
    }
    announce(&state, session.user.id).await;
    Ok((StatusCode::CREATED, Json(scheduled)))
}

/// `GET /v1/scheduled`: yours, soonest first.
pub async fn list_scheduled(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<ScheduledListResponse>, AppError> {
    let messages = store::list(&state.pool, session.user.id).await?;
    Ok(Json(ScheduledListResponse { messages }))
}

/// `PATCH /v1/scheduled/{id}`.
pub async fn edit_scheduled(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<EditScheduledRequest>, JsonRejection>,
) -> Result<Json<ScheduledMessageDto>, AppError> {
    let id = parse_id::<ScheduledMessageId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit(RateLimitKind::Messages, session.user.id)?;
    let edited = store::edit(&state.pool, session.user.id, id, req).await?;
    announce(&state, session.user.id).await;
    Ok(Json(edited))
}

/// `DELETE /v1/scheduled/{id}`.
pub async fn cancel_scheduled(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<ScheduledMessageId>(&id)?;
    store::cancel(&state.pool, session.user.id, id).await?;
    announce(&state, session.user.id).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Tell `author`'s devices their list as it now is. Best effort: the change is made, and
/// an app that missed this reads the list again when it reconnects.
pub(super) async fn announce(state: &AppState, author: UserId) {
    let turn = state.scheduled_told.turn();
    match store::list(&state.pool, author).await {
        Ok(messages) => {
            let frame = ServerFrame::ScheduledChanged(ScheduledListResponse { messages });
            (state.scheduled_told).in_turn(author, turn, || {
                state.hub.send_to_user(author, &frame);
            });
        }
        Err(e) => tracing::warn!(error = %e, "reading scheduled messages to announce failed"),
    }
}
