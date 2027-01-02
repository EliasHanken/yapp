//! HTTP handlers for making an app and linking its computer. What's allowed is in [`super`].

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, InstallationId};
use yapp_protocol::apps::InstallationDto;
use yapp_protocol::keys::ProofRequest;
use yapp_protocol::making::{
    AppLinkDto, LinkCodeDto, MadeBotDto, MadeBotResponse, MadePanelResponse, MakeBotRequest,
    MakePanelRequest, RunGamesRequest, TradeCodeRequest, TradeCodeResponse,
};

use super::{Lets, bots};
use crate::account::{Proven, proof_in};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::client_addr::Client;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

pub async fn make(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<MakePanelRequest>, JsonRejection>,
) -> Result<Json<MadePanelResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(mut req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        let proven = Proven::check(&state, &session, req.proof.take()).await?;
        super::make(&state, &proven, channel, &req).await
    })
    .await
    .map(Json)
}

pub async fn make_bot(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<MakeBotRequest>, JsonRejection>,
) -> Result<Json<MadeBotResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(mut req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        let proven = Proven::check(&state, &session, req.proof.take()).await?;
        bots::make(&state, &proven, channel, &req).await
    })
    .await
    .map(Json)
}

pub async fn bot(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<MadeBotDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    bots::look(&state, session.user.id, installation)
        .await
        .map(Json)
}

pub async fn open(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<StatusCode, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move { bots::open(&state, actor, installation).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn link(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<AppLinkDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    super::link(&state, session.user.id, installation)
        .await
        .map(Json)
}

pub async fn new_code(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
    body: Result<Option<Json<ProofRequest>>, JsonRejection>,
) -> Result<Json<LinkCodeDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let proof = proof_in(body)?;
    let proven = Proven::check(&state, &session, proof).await?;
    super::new_code(&state, &proven, installation)
        .await
        .map(Json)
}

pub async fn let_write(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<InstallationDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    state.limit_change(session.user.id)?;
    super::let_it(&state, session.user.id, installation, Lets::Write)
        .await
        .map(Json)
}

/// `POST /v1/installations/{id}/games`: the app may be the program of the games that name it,
/// if they're the ones that were shown.
pub async fn let_run_its_games(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
    body: Result<Json<RunGamesRequest>, JsonRejection>,
) -> Result<Json<InstallationDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    state.limit_change(session.user.id)?;
    let Json(shown) = body.map_err(json_error)?;
    let lets = Lets::RunItsGames(shown.games);
    super::let_it(&state, session.user.id, installation, lets)
        .await
        .map(Json)
}

/// Nobody is signed in here: the code is all there is. Each try counts, right or wrong.
pub async fn trade(
    State(state): State<AppState>,
    client: Client,
    body: Result<Json<TradeCodeRequest>, JsonRejection>,
) -> Result<Json<TradeCodeResponse>, AppError> {
    let key = client.limit_key().to_string();
    state
        .link_code_limiter
        .check(&key)
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move { super::trade(&state, &req).await })
        .await
        .map(Json)
}
