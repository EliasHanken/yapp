//! `/v1/events`, `/v1/channels/{id}/events/…` and `/v1/workspaces/{id}/event-settings`
//! (`events.v1`). Apps without it are answered as on an unknown route.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelEventId, ChannelId, WorkspaceId};
use yapp_protocol::channel_events::{
    ChangeEventRequest, EventChange, EventDay, EventPeopleResponse, EventResponse,
    EventSettingsDto, EventsResponse, GoingRequest, InterestRequest, NewEvent,
    UpdateEventSettingsRequest,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{MessageDto, RateLimitKind};

use super::answers::{self, Answered};
use super::making::{self, Changed, CheckedEvent};
use super::{reminders, settings, store};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::chat;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, parse_id};
use crate::hub::Audience;
use crate::messaging::Content;

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.events {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

fn parse_path((channel, event): (String, String)) -> Result<(ChannelId, ChannelEventId), AppError> {
    Ok((parse_id(&channel)?, parse_id(&event)?))
}

/// A date as it stands in a path; one that isn't a date is one no event has.
fn parse_day(day: &str) -> Result<time::Date, AppError> {
    EventDay::parse(day).map(|d| d.0).ok_or(AppError::NotFound)
}

/// `GET /v1/events`: what's coming in every channel you can read.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<EventsResponse>, AppError> {
    require(features)?;
    let events = store::coming(&state.pool, session.user.id).await?;
    Ok(Json(EventsResponse { events }))
}

/// `POST /v1/channels/{id}/events`: posted as a message, whose limits it has.
pub async fn make(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
    body: Result<Json<NewEvent>, JsonRejection>,
) -> Result<(StatusCode, Json<MessageDto>), AppError> {
    require(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let content = Content::event(CheckedEvent::parse(&req.event)?);
    let me = session.user.id;
    state.limit(RateLimitKind::Messages, me)?;
    let sent = chat::post(&state, me, channel, req.client_message_id, content).await?;
    let status = sent.status();
    Ok((status, answer(&state, &session, sent.message).await?))
}

/// `PUT /v1/channels/{id}/events/{event}`.
pub async fn change(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(path): Path<(String, String)>,
    body: Result<Json<ChangeEventRequest>, JsonRejection>,
) -> Result<Json<MessageDto>, AppError> {
    require(features)?;
    let (channel, event) = parse_path(path)?;
    let Json(req) = body.map_err(json_error)?;
    let new = CheckedEvent::parse(&req.event)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Messages, me)?;
    let changed = making::change(&state.pool, me, channel, event, req.version, &new).await?;
    publish(&state, &session, channel, changed).await
}

/// `POST /v1/channels/{id}/events/{event}/cancel`.
pub async fn cancel(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(path): Path<(String, String)>,
) -> Result<Json<MessageDto>, AppError> {
    require(features)?;
    let (channel, event) = parse_path(path)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Messages, me)?;
    let changed = making::cancel(&state.pool, me, channel, event).await?;
    publish(&state, &session, channel, changed).await
}

/// Tell everyone reading `channel` of a changed event, and whoever's Activity says so;
/// answer with its message.
async fn publish(
    state: &AppState,
    session: &AuthedSession,
    channel: ChannelId,
    changed: Changed,
) -> Result<Json<MessageDto>, AppError> {
    chat::publish_edit(state, channel, &changed.message, &changed.inboxes).await;
    answer(state, session, changed.message).await
}

/// `message` as the caller sees it, with what its event is to them.
async fn answer(
    state: &AppState,
    session: &AuthedSession,
    message: MessageDto,
) -> Result<Json<MessageDto>, AppError> {
    let mut answer = [message];
    let mut conn = state.pool.acquire().await?;
    super::attach_mine(&mut conn, session.user.id, &mut answer).await?;
    let [message] = answer;
    Ok(Json(message))
}

/// `PUT /v1/channels/{id}/events/{event}/interest`.
pub async fn set_interest(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(path): Path<(String, String)>,
    body: Result<Json<InterestRequest>, JsonRejection>,
) -> Result<Json<EventResponse>, AppError> {
    require(features)?;
    let (channel, event) = parse_path(path)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Votes, me)?;
    let InterestRequest { interested, remind } = req;
    let answered = answers::interest(&state.pool, me, channel, event, interested, remind).await?;
    Ok(answered_by(&state, &session, answered))
}

/// `PUT /v1/channels/{id}/events/{event}/going/{day}`.
pub async fn set_going(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, event, day)): Path<(String, String, String)>,
    body: Result<Json<GoingRequest>, JsonRejection>,
) -> Result<Json<EventResponse>, AppError> {
    require(features)?;
    let (channel, event) = parse_path((channel, event))?;
    let day = parse_day(&day)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Votes, me)?;
    let answered = answers::going(
        &state.pool,
        me,
        channel,
        event,
        (day, req.starts_at),
        req.going,
    )
    .await?;
    Ok(answered_by(&state, &session, answered))
}

/// Tell the caller's devices of their answer, and those reading the channel if they see
/// something new.
fn answered_by(
    state: &AppState,
    session: &AuthedSession,
    answered: Answered,
) -> Json<EventResponse> {
    let Answered {
        event,
        rev,
        seen_by_all,
    } = answered;
    if seen_by_all {
        let frame = ServerFrame::EventChanged(Box::new(EventChange {
            channel_id: event.channel_id,
            message_id: event.message_id,
            rev,
            event: event.shared(),
        }));
        let hub = &state.hub;
        hub.publish_to(event.channel_id, &frame, Audience::Events);
    }
    reminders::announce(state, session.user.id);
    Json(EventResponse { event, rev })
}

/// `GET /v1/channels/{id}/events/{event}/going/{day}`: everyone going that day.
pub async fn going(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, event, day)): Path<(String, String, String)>,
) -> Result<Json<EventPeopleResponse>, AppError> {
    require(features)?;
    let (channel, event) = parse_path((channel, event))?;
    let day = parse_day(&day)?;
    let people = store::going(&state.pool, session.user.id, channel, event, day).await?;
    Ok(Json(EventPeopleResponse { people }))
}

/// `DELETE /v1/channels/{id}/events/{event}/reminder`. Putting away one that isn't there
/// is fine.
pub async fn put_away_reminder(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(path): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let (_, event) = parse_path(path)?;
    let me = session.user.id;
    state.limit_change(me)?;
    if reminders::put_away(&state.pool, me, event).await? {
        reminders::announce(&state, me);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/workspaces/{id}/event-settings`.
pub async fn get_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
) -> Result<Json<EventSettingsDto>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let who = settings::get(&state.pool, session.user.id, workspace).await?;
    Ok(Json(EventSettingsDto { who }))
}

/// `PUT /v1/workspaces/{id}/event-settings`.
pub async fn set_settings(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<UpdateEventSettingsRequest>, JsonRejection>,
) -> Result<Json<EventSettingsDto>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit_change(me)?;
    let members = settings::set(&state.pool, me, workspace, req.who).await?;
    // Whether each may make one is in their workspace list.
    state.directory_changed(&members);
    Ok(Json(EventSettingsDto { who: req.who }))
}
