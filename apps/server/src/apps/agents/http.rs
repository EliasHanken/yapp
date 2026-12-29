//! The routes about agents, for people and for agents ([`yapp_protocol::agents`]). Who may do what
//! is in [`super`]. Only on a server started with `--docs` and `--mcp`.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use yapp_domain::{DocId, UserId, WorkspaceId};
use yapp_protocol::agents::{
    AgentDocResponse, AgentDocsResponse, AgentDto, AgentsResponse, LetAgentInRequest,
    MadeAgentResponse, MakeAgentRequest,
};

use crate::app::AppState;
use crate::apps::bot::AgentOrBot;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// For people.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspaces/{id}/agents", get(list).post(make))
        .route("/v1/agents/{bot}/places", put(let_in))
        .route("/v1/agents/{bot}/places/docs/{doc}", delete(take_out))
}

/// For the agent itself, on the bot API.
pub(crate) fn bot_routes() -> Router<AppState> {
    Router::new()
        .route("/v1/bot/docs", get(docs))
        .route("/v1/bot/docs/{id}", get(page))
}

async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<AgentsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let agents = super::list(&state, session.user.id, workspace).await?;
    Ok(Json(AgentsResponse { agents }))
}

async fn make(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<MakeAgentRequest>, JsonRejection>,
) -> Result<Json<MadeAgentResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move { super::make(&state, actor, workspace, &req).await })
        .await
        .map(Json)
}

async fn let_in(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(bot): Path<String>,
    body: Result<Json<LetAgentInRequest>, JsonRejection>,
) -> Result<Json<AgentDto>, AppError> {
    let bot = parse_id::<UserId>(&bot)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move { super::let_in(&state, actor, bot, &req).await })
        .await
        .map(Json)
}

async fn take_out(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((bot, doc)): Path<(String, String)>,
) -> Result<Json<AgentDto>, AppError> {
    let (bot, doc) = (parse_id::<UserId>(&bot)?, parse_id::<DocId>(&doc)?);
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move { super::take_out(&state, actor, bot, doc).await })
        .await
        .map(Json)
}

async fn docs(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
) -> Result<Json<AgentDocsResponse>, AppError> {
    super::docs(&state, &bot).await.map(Json)
}

async fn page(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(doc): Path<String>,
) -> Result<Json<AgentDocResponse>, AppError> {
    let doc = parse_id::<DocId>(&doc)?;
    super::page(&state, &bot, doc).await.map(Json)
}
