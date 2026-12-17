//! HTTP handlers for polls: vote, take back, close, edit, and who voted. Each change that
//! did something goes live as `poll.changed` (an edit as the message's update) to the
//! channel's readers only, through the hub.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use uuid::Uuid;
use yapp_domain::{
    ChannelId, MessageBody, MessageId, PollOptionId, PollOptions, PollQuestion, UserId,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{MessageDto, RateLimitKind};
use yapp_protocol::polls::{
    EditPollRequest, OptionVoters, PollChange, PollResponse, PollVotersResponse, VoteDto,
};

use super::votes::{self, Changed};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id};
use crate::messaging::Revision;
use crate::profiles::user_dto;
use crate::{authz, reactions};

/// `PUT /v1/channels/{id}/messages/{message_id}/poll/votes/{option_id}`.
pub async fn add_vote(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(path): Path<(String, String, String)>,
) -> Result<Json<PollResponse>, AppError> {
    set_vote(state, session, path, true).await
}

/// `DELETE /v1/channels/{id}/messages/{message_id}/poll/votes/{option_id}`.
pub async fn remove_vote(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(path): Path<(String, String, String)>,
) -> Result<Json<PollResponse>, AppError> {
    set_vote(state, session, path, false).await
}

async fn set_vote(
    state: AppState,
    session: AuthedSession,
    (channel, message, option): (String, String, String),
    on: bool,
) -> Result<Json<PollResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let option = option
        .parse::<PollOptionId>()
        .map_err(|_| AppError::InvalidRequest("that option isn't in this poll".into()))?;
    let actor = session.user.id;
    state.limit(RateLimitKind::Votes, actor)?;
    let changed = votes::vote(&state.pool, actor, channel, message, option, on).await?;
    Ok(Json(publish(
        &state,
        channel,
        message,
        changed,
        Some(actor),
    )))
}

/// `POST /v1/channels/{id}/messages/{message_id}/poll/close`: its author ends it now.
pub async fn close_poll(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<Json<PollResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    state.limit(RateLimitKind::Messages, session.user.id)?;
    let changed = votes::close(&state.pool, session.user.id, channel, message).await?;
    Ok(Json(publish(&state, channel, message, changed, None)))
}

/// Tell the channel's readers of `changed`, if it changed anything (a vote by `voter`,
/// or a close), and answer with the poll as the actor sees it.
fn publish(
    state: &AppState,
    channel: ChannelId,
    message: MessageId,
    changed: Changed,
    voter: Option<UserId>,
) -> PollResponse {
    if let Some(rev) = changed.rev {
        let vote = voter.map(|user_id| VoteDto {
            user_id,
            choices: changed.poll.mine.clone().unwrap_or_default(),
        });
        let frame = ServerFrame::PollChanged(PollChange {
            channel_id: channel,
            message_id: message,
            rev,
            poll: changed.poll.shared(),
            vote,
        });
        state.hub.publish_to(channel, &frame, changed.audience);
    }
    PollResponse {
        poll: changed.poll,
        rev: changed.message_rev,
    }
}

/// `PATCH /v1/channels/{id}/messages/{message_id}/poll`: the author's new question, and
/// new options while nobody has voted. Published as the message's update.
pub async fn edit_poll(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
    body: Result<Json<EditPollRequest>, JsonRejection>,
) -> Result<Json<MessageDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let Json(req) = body.map_err(json_error)?;
    let invalid = |e: yapp_domain::PollError| AppError::InvalidRequest(e.to_string());
    let question = PollQuestion::parse(&req.question).map_err(invalid)?;
    let options = req
        .options
        .as_deref()
        .map(PollOptions::parse)
        .transpose()
        .map_err(invalid)?;
    let text = MessageBody::parse(question.as_str())
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit(RateLimitKind::Messages, session.user.id)?;
    let revision = Revision {
        poll: options,
        ..Revision::text(Some(text))
    };
    let edited = crate::chat::edit(&state, session.user.id, channel, message, revision).await?;
    let mut answer = [edited];
    let mut conn = state.pool.acquire().await?;
    reactions::attach(&mut conn, session.user.id, &mut answer).await?;
    super::attach_mine(&mut conn, session.user.id, &mut answer).await?;
    let [message] = answer;
    Ok(Json(message))
}

/// `GET /v1/channels/{id}/messages/{message_id}/poll/voters`: who picked each option,
/// for anyone who can read the channel.
pub async fn poll_voters(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<Json<PollVotersResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let mut conn = state.pool.acquire().await?;
    if !authz::can_read(&mut conn, session.user.id, channel).await? {
        return Err(AppError::NotFound);
    }
    let options: Vec<Uuid> = sqlx::query_scalar(
        "SELECT o.id FROM poll_options o JOIN messages m ON m.id = o.message_id \
         WHERE o.message_id = $1 AND m.channel_id = $2 AND m.deleted_at IS NULL \
         ORDER BY o.position",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    if options.is_empty() {
        return Err(AppError::NotFound);
    }
    let votes: Vec<(Uuid, Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT v.option_id, u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM poll_votes v JOIN users u ON u.id = v.user_id \
         WHERE v.message_id = $1 ORDER BY v.created_at, u.username",
    )
    .bind(message.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let mut out: Vec<OptionVoters> = options
        .iter()
        .map(|id| OptionVoters {
            option_id: PollOptionId::from_uuid(*id),
            voters: Vec::new(),
        })
        .collect();
    for (option, id, username, display_name, avatar, bot) in votes {
        if let Some(entry) = out.iter_mut().find(|o| o.option_id.as_uuid() == option) {
            entry
                .voters
                .push(user_dto(id, username, display_name, avatar, bot));
        }
    }
    Ok(Json(PollVotersResponse { options: out }))
}
