//! HTTP handlers for bots that play in voice rooms (`bots.voice.v1`), and for who allows it where.

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::StatusCode;
use serde::Deserialize;
use yapp_domain::{ChannelId, InstallationId};
use yapp_protocol::bot_voice::{
    AppVoiceRoomsResponse, BotVoiceRooms, HereRequest, HereResponse, PlaceResponse,
};

use super::rooms;
use crate::app::AppState;
use crate::apps::api::count;
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// `GET /v1/bot/voice`.
pub async fn of_bot(
    State(state): State<AppState>,
    bot: BotPrincipal,
) -> Result<Json<BotVoiceRooms>, AppError> {
    super::of_bot(&state, &bot).await.map(Json)
}

/// `?pass=` on `PUT /v1/bot/voice/{channel}`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassQuery {
    #[serde(default)]
    pass: bool,
}

/// `PUT /v1/bot/voice/{channel}`. Counted before it's read.
pub async fn come_in(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(room): Path<String>,
    query: Result<Query<PassQuery>, QueryRejection>,
    req: Request,
) -> Result<(StatusCode, Json<PlaceResponse>), AppError> {
    count(&state, &bot, Use::Place)?;
    let room = parse_id::<ChannelId>(&room)?;
    let Query(PassQuery { pass }) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let Json(req) = Json::from_request(req, &state).await.map_err(json_error)?;
    to_the_end(async move {
        let placed = super::come_in(&state, &bot, room, req, pass).await?;
        let status = match placed.pass {
            Some(_) => StatusCode::CREATED,
            None => StatusCode::OK,
        };
        Ok((status, Json(placed)))
    })
    .await
}

/// `DELETE /v1/bot/voice/{channel}`.
pub async fn leave(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(room): Path<String>,
) -> Result<StatusCode, AppError> {
    super::leave(&state, &bot, parse_id::<ChannelId>(&room)?)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/bot/voice/{channel}/here`.
pub async fn here(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(room): Path<String>,
    body: Result<Json<HereRequest>, JsonRejection>,
) -> Result<Json<HereResponse>, AppError> {
    let room = parse_id::<ChannelId>(&room)?;
    let Json(req) = body.map_err(json_error)?;
    super::here(&state, &bot, room, &req.ids).await.map(Json)
}

/// `GET /v1/installations/{id}/voice-rooms`.
pub async fn rooms(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<AppVoiceRoomsResponse>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    rooms::list(&state, session.user.id, installation)
        .await
        .map(Json)
}

/// `PUT /v1/installations/{id}/voice-rooms/{channel}`.
pub async fn allow(
    state: State<AppState>,
    session: AuthedSession,
    at: Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    set(state, session, at, true).await
}

/// `DELETE /v1/installations/{id}/voice-rooms/{channel}`.
pub async fn stop_allowing(
    state: State<AppState>,
    session: AuthedSession,
    at: Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    set(state, session, at, false).await
}

async fn set(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((installation, room)): Path<(String, String)>,
    allowed: bool,
) -> Result<StatusCode, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let room = parse_id::<ChannelId>(&room)?;
    to_the_end(async move {
        rooms::set(&state, session.user.id, installation, room, allowed).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
