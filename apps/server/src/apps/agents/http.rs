//! The routes about agents, for people and for agents ([`yapp_protocol::agents`]). Who may do what
//! is in [`super`]. Only on a server started with `--docs` and `--mcp`.

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use yapp_domain::{
    AgentStopId, ChannelId, DocId, InstallationId, MAX_DOC_CHANGES_BYTES, MessageId, UserId,
    WorkspaceId,
};
use yapp_protocol::agent_doing::SayAgentDoingRequest;
use yapp_protocol::agent_offer::SayAgentOfferRequest;
use yapp_protocol::agent_stops::{AgentsGoOnRequest, MyAgentsResponse, SayAgentStopRequest};
use yapp_protocol::agent_tabs::{
    AllowTabsRequest, EndTabRequest, JobPage, KeepTabRequest, MakeTabRequest, TabAgentDto,
    TabAgentsResponse,
};
use yapp_protocol::agents::{
    AgentDocDto, AgentDocResponse, AgentDocsResponse, AgentDto, AgentReadersDto, AgentsResponse,
    ChangeDocRequest, ChangedDocResponse, LetAgentInRequest, LinkAgentRequest, MadeAgentResponse,
    MakeAgentRequest, MakePageRequest,
};
use yapp_protocol::docs::DocPictureDto;
use yapp_protocol::making::LinkCodeDto;
use yapp_protocol::panels::{PanelDto, SetPanelResponse};

use super::{NewAgent, doing, offers, stops};
use crate::app::AppState;
use crate::apps::bot::{AgentOrBot, EvenStopped};
use crate::apps::panels::jobs;
use crate::auth::AuthedSession;
use crate::docs;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id, password_change_key};

/// The changes, each letter written as `\\u0000`, and what's around them.
const MAX_CHANGES_BODY: usize = MAX_DOC_CHANGES_BYTES * 6 + 4 * 1024;

/// For people.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspaces/{id}/agents", get(list).post(make))
        .route("/v1/workspaces/{id}/agents/stop", post(stop_here))
        .route("/v1/workspaces/{id}/agents/go-on", post(go_on))
        .route("/v1/agents/stop", get(mine).post(stop_mine))
        .route("/v1/agents/{bot}/link", post(link))
        .route("/v1/agents/{bot}/places", put(let_in))
        .route("/v1/agents/{bot}/places/docs/{doc}", delete(take_out))
        .route("/v1/channels/{id}/agent-tabs", get(tab_agents))
        .route(
            "/v1/channels/{id}/agent-tabs/{installation}",
            put(allow_tabs),
        )
        .route(
            "/v1/channels/{id}/panels/{installation}/{panel_id}/kept",
            put(keep_tab),
        )
}

/// For the agent itself, on the bot API.
pub(crate) fn bot_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/bot/docs",
            get(pages)
                .post(make_page)
                .layer(DefaultBodyLimit::max(docs::MAX_BODY_BYTES)),
        )
        .route("/v1/bot/offer", put(say_offer))
        .route("/v1/bot/stops/{id}", post(says_stopped))
        .route("/v1/bot/docs/{id}", get(page))
        .route("/v1/bot/docs/{id}/readers", get(page_readers))
        .route("/v1/bot/channels/{id}/readers", get(channel_readers))
        .route("/v1/bot/channels/{id}/tabs", post(make_tab))
        .route("/v1/bot/channels/{id}/tabs/{order}", put(set_tab))
        .route("/v1/bot/channels/{id}/tabs/{order}/end", post(end_tab))
        .route(
            "/v1/bot/channels/{id}/doing/{order}",
            put(say_doing).delete(doing_is_over),
        )
        .route(
            "/v1/bot/docs/{id}/edits",
            post(change).layer(DefaultBodyLimit::max(MAX_CHANGES_BODY)),
        )
}

/// The one it sends files to, for the router without the others' limits.
pub(crate) fn bot_uploads() -> Router<AppState> {
    Router::new().route("/v1/bot/docs/{id}/pictures", post(add_picture))
}

async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<AgentsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    super::list(&state, session.user.id, workspace)
        .await
        .map(Json)
}

async fn mine(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<MyAgentsResponse>, AppError> {
    stops::mine(&state, session.user.id).await.map(Json)
}

async fn stop_mine(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<MyAgentsResponse>, AppError> {
    let actor = session.user.id;
    state.limit_agent_stop(actor)?;
    to_the_end(async move { stops::stop_mine(&state, actor).await })
        .await
        .map(Json)
}

async fn stop_here(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<AgentsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let actor = session.user.id;
    state.limit_agent_stop(actor)?;
    to_the_end(async move { stops::stop_here(&state, actor, workspace).await })
        .await
        .map(Json)
}

async fn go_on(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<AgentsGoOnRequest>, JsonRejection>,
) -> Result<Json<AgentsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move { stops::go_on(&state, actor, workspace, req.stop).await })
        .await
        .map(Json)
}

async fn says_stopped(
    State(state): State<AppState>,
    EvenStopped(bot): EvenStopped,
    Path(stop): Path<String>,
    body: Result<Json<SayAgentStopRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let stop = parse_id::<AgentStopId>(&stop)?;
    let Json(said) = body.map_err(json_error)?;
    stops::answers(&state, &bot, stop, said.over).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn make(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<MakeAgentRequest>, JsonRejection>,
) -> Result<Json<MadeAgentResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let new = NewAgent::read(req)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    limit_password(&state, &session)?;
    to_the_end(async move { super::make(&state, actor, workspace, new).await })
        .await
        .map(Json)
}

async fn link(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(bot): Path<String>,
    body: Result<Json<LinkAgentRequest>, JsonRejection>,
) -> Result<Json<LinkCodeDto>, AppError> {
    let bot = parse_id::<UserId>(&bot)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    limit_password(&state, &session)?;
    to_the_end(async move { super::link(&state, actor, bot, &req).await })
        .await
        .map(Json)
}

/// A guess at the password, counted with those at changing it: a stolen session can't try them
/// here either.
fn limit_password(state: &AppState, session: &AuthedSession) -> Result<(), AppError> {
    let key = password_change_key(session);
    state.login_limiter.check(&key).map_err(|r| {
        let retry_after_s = r.0;
        AppError::RateLimited {
            retry_after_s,
            limit: None,
        }
    })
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

async fn pages(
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

async fn page_readers(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(doc): Path<String>,
) -> Result<Json<AgentReadersDto>, AppError> {
    let doc = parse_id::<DocId>(&doc)?;
    super::page_readers(&state, &bot, doc).await.map(Json)
}

async fn channel_readers(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(channel): Path<String>,
) -> Result<Json<AgentReadersDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    super::channel_readers(&state, &bot, channel)
        .await
        .map(Json)
}

async fn change(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(doc): Path<String>,
    body: Result<Json<ChangeDocRequest>, JsonRejection>,
) -> Result<Json<ChangedDocResponse>, AppError> {
    let doc = parse_id::<DocId>(&doc)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move { super::change(&state, &bot, doc, &req).await })
        .await
        .map(Json)
}

async fn make_page(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    body: Result<Json<MakePageRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<AgentDocDto>), AppError> {
    let Json(req) = body.map_err(json_error)?;
    let made = to_the_end(async move { super::make_page(&state, &bot, &req).await });
    Ok((StatusCode::CREATED, Json(made.await?)))
}

async fn add_picture(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(doc): Path<String>,
    body: Body,
) -> Result<(StatusCode, Json<DocPictureDto>), AppError> {
    let doc = parse_id::<DocId>(&doc)?;
    let picture = super::add_picture(&state, &bot, doc, body).await?;
    Ok((StatusCode::CREATED, Json(picture)))
}

async fn tab_agents(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<Json<TabAgentsResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    jobs::list(&state, session.user.id, channel).await.map(Json)
}

async fn allow_tabs(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, installation)): Path<(String, String)>,
    body: Result<Json<AllowTabsRequest>, JsonRejection>,
) -> Result<Json<TabAgentDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let installation = parse_id::<InstallationId>(&installation)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move { jobs::allow(&state, actor, channel, installation, &req).await })
        .await
        .map(Json)
}

async fn keep_tab(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, installation, panel)): Path<(String, String, String)>,
    body: Result<Json<KeepTabRequest>, JsonRejection>,
) -> Result<Json<PanelDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let installation = parse_id::<InstallationId>(&installation)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(
        async move { jobs::keep(&state, actor, channel, (installation, &panel), &req).await },
    )
    .await
    .map(Json)
}

async fn make_tab(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(channel): Path<String>,
    body: Result<Json<MakeTabRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<SetPanelResponse>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let made = to_the_end(async move { jobs::make(&state, &bot, channel, &req).await });
    Ok((StatusCode::CREATED, Json(made.await?)))
}

async fn set_tab(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path((channel, order)): Path<(String, String)>,
    body: Result<Json<JobPage>, JsonRejection>,
) -> Result<Json<SetPanelResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let order = parse_id::<MessageId>(&order)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move { jobs::set(&state, &bot, channel, order, &req).await })
        .await
        .map(Json)
}

async fn end_tab(
    State(state): State<AppState>,
    EvenStopped(bot): EvenStopped,
    Path((channel, order)): Path<(String, String)>,
    body: Result<Json<EndTabRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let order = parse_id::<MessageId>(&order)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        jobs::end_by_agent(&state, &bot, channel, order, &req).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn say_offer(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    body: Result<Json<SayAgentOfferRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(said) = body.map_err(json_error)?;
    to_the_end(async move {
        offers::says(&state, &bot, said).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn say_doing(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path((channel, order)): Path<(String, String)>,
    body: Result<Json<SayAgentDoingRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let job = (
        parse_id::<ChannelId>(&channel)?,
        parse_id::<MessageId>(&order)?,
    );
    let said = body.map(|Json(said)| said).map_err(json_error);
    to_the_end(async move {
        doing::says(&state, &bot, job, said).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn doing_is_over(
    State(state): State<AppState>,
    EvenStopped(bot): EvenStopped,
    Path((channel, order)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let job = (
        parse_id::<ChannelId>(&channel)?,
        parse_id::<MessageId>(&order)?,
    );
    to_the_end(async move {
        doing::is_over(&state, &bot, job).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
