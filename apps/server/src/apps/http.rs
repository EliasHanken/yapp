//! HTTP handlers for apps, installations and the bot API. Authorization is in
//! [`super::registry`], [`super::installs`] and [`super::api`]; handlers authenticate and
//! translate.

use std::sync::{Arc, OnceLock};

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, MatchedPath, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::Response;
use serde::Deserialize;
use yapp_domain::{AppId, ChannelId, InstallationId, InteractionId, MessageId, WorkspaceId};
use yapp_protocol::apps::{
    AppDto, AppLogResponse, Approval, BotSelfDto, BotTokenResponse, DeveloperInstallationsResponse,
    InstallAppRequest, InstallAppResponse, InstallationDto, ListAppsResponse,
    ListInstallationsResponse, ManifestUpload, RegisterAppResponse, SetKilledRequest,
    SetWebhookRequest, UpdateAppRequest, WebhookDto, WebhookSecretResponse, WorkspaceAppsResponse,
};
use yapp_protocol::bot::{
    BotEditRequest, BotHistoryResponse, BotMembersResponse, BotMessageDto, BotPostRequest,
    BotReadersRequest, BotReadersResponse,
};
use yapp_protocol::bot_storage::{PutStorageRequest, StoredValueDto};
use yapp_protocol::interactions::{
    BotAnswerRequest, BotAnswerResponse, CommandsResponse, InteractRequest, InteractResponse,
    InteractionOutcome,
};
use yapp_protocol::keys::ProofRequest;
use yapp_protocol::live_lines::{LinesAnswer, OpenLinesRequest};
use yapp_protocol::panels::{
    AddPanelRequest, AvailablePanelsResponse, BotPanelsResponse, ChangePanelRequest,
    ClearPanelResponse, PanelAnswer, PanelDto, PanelGone, PanelsResponse, SetPanelResponse,
};
use yapp_protocol::widgets::{SetWidgetRequest, WidgetDto, WidgetsResponse};

use crate::account::{Proven, proof_in};
use crate::app::AppState;
use crate::apps::app_log::{self, Caller, Refusal};
use crate::apps::bot::{self, AgentOrBot, BotPrincipal, EvenStopped};
use crate::apps::limits::Use;
use crate::apps::panels::{Place, Whose};
use crate::apps::{
    api, directory, installs, interactions, panels, registry, secrets, storage, tokens, widgets,
};
use crate::auth::AuthedSession;
use crate::error::{AppError, ErrorFacts};
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{HistoryQuery, json_error, parse_id, require_instance_admin};

impl FromRequestParts<AppState> for BotPrincipal {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let AgentOrBot(bot) = AgentOrBot::from_request_parts(parts, state).await?;
        match bot.owner {
            None => Ok(bot),
            // It exists for other bots, and a route's name is no secret.
            Some(_) => Err(AppError::Forbidden),
        }
    }
}

impl FromRequestParts<AppState> for AgentOrBot {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let EvenStopped(bot) = EvenStopped::from_request_parts(parts, state).await?;
        match bot.stopped {
            true => Err(AppError::AgentsStopped),
            false => Ok(AgentOrBot(bot)),
        }
    }
}

impl FromRequestParts<AppState> for EvenStopped {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let token = bot::bearer(&parts.headers).ok_or(AppError::Unauthorized)?;
        let bot = bot::authenticate_any(state, token).await?;
        // Who it is, for [`log_refusals`] around the handler.
        if let Some(slot) = parts.extensions.get::<CallerSlot>() {
            let _ = slot.0.set(Caller {
                installation: bot.installation,
                app: bot.app,
                workspace: bot.workspace,
            });
        }
        Ok(EvenStopped(bot))
    }
}

/// Where [`BotPrincipal`]'s extractor leaves who the bot is, for [`log_refusals`]: a
/// request's extensions don't come back with its response.
#[derive(Clone, Default)]
struct CallerSlot(Arc<OnceLock<Caller>>);

/// Looking under a storage key with nothing there (`404`) is how a bot finds out: no
/// refusal, so not one for its log.
const NOTHING_KEPT: &str = "GET /v1/bot/storage/{key}";

/// Around the bot API: a request refused (`4xx` or `5xx`) after its bot's token checked
/// out goes in its app's log, by its method, route template and error code; never its
/// ids, query, body or the answer's message. A request whose token didn't check out
/// belongs to no app, so it goes nowhere.
pub async fn log_refusals(
    State(state): State<AppState>,
    matched: Option<MatchedPath>,
    mut request: Request,
    next: Next,
) -> Response {
    let slot = CallerSlot::default();
    request.extensions_mut().insert(slot.clone());
    let route = matched.map(|m| format!("{} {}", request.method(), m.as_str()));
    let response = next.run(request).await;
    let status = response.status();
    if (status.is_client_error() || status.is_server_error())
        && let (Some(caller), Some(route)) = (slot.0.get(), route)
        && !(status == StatusCode::NOT_FOUND && route == NOTHING_KEPT)
    {
        let facts = response.extensions().get::<ErrorFacts>().copied();
        let code = facts.and_then(|f| match serde_json::to_value(f.code) {
            Ok(serde_json::Value::String(code)) => Some(code),
            _ => None,
        });
        let refusal = Refusal {
            route: &route,
            status: status.as_u16(),
            code: code.as_deref(),
            detail: facts.and_then(|f| f.detail),
        };
        app_log::refused(&state, *caller, &refusal).await;
    }
    response
}

pub async fn register(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<ManifestUpload>, JsonRejection>,
) -> Result<Json<RegisterAppResponse>, AppError> {
    // Anyone, unless the operator registers for admins only (ADR-0016's 2026-12-20
    // amendment); the registry checks, with the developer's other rules.
    let Json(req) = body.map_err(json_error)?;
    let (app, webhook_secret) = registry::register(
        &state.pool,
        &state.config.two_factor_key,
        session.user.id,
        state.config.app_registration,
        &state.config.official_bots,
        &req.manifest,
    )
    .await?;
    Ok(Json(RegisterAppResponse {
        app,
        webhook_secret,
    }))
}

pub async fn mine(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<ListAppsResponse>, AppError> {
    let apps = registry::mine(&state.pool, session.user.id).await?;
    Ok(Json(ListAppsResponse { apps }))
}

/// `GET /v1/apps/{app}`: for its developer and those who may install it; `404` to
/// anyone else.
pub async fn get_app(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
) -> Result<Json<AppDto>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    Ok(Json(
        registry::get(&state.pool, app, session.user.id).await?,
    ))
}

/// `GET /v1/apps/lookup/{manifest_id}`: an app by its manifest's id, for the same people
/// as [`get_app`].
pub async fn lookup_app(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(manifest_id): Path<String>,
) -> Result<Json<AppDto>, AppError> {
    let app = registry::by_manifest_id(&state.pool, &manifest_id, session.user.id).await?;
    Ok(Json(app))
}

pub async fn upload(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
    body: Result<Json<ManifestUpload>, JsonRejection>,
) -> Result<Json<AppDto>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let official = &state.config.official_bots;
        let uploaded =
            registry::upload(&state.pool, session.user.id, app, official, &req.manifest).await?;
        // Where it's installed it may run on that version now, with other panels.
        super::changed(&state, Whose::App(app)).await;
        Ok(Json(uploaded))
    })
    .await
}

/// `PATCH /v1/apps/{app}`: its developer pauses or resumes it, or shares it; `404` to
/// anyone else.
pub async fn update_app(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
    body: Result<Json<UpdateAppRequest>, JsonRejection>,
) -> Result<Json<AppDto>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    let Json(change) = body.map_err(json_error)?;
    to_the_end(async move {
        let (updated, stopped_or_started) =
            registry::update(&state.pool, session.user.id, app, &change).await?;
        if stopped_or_started {
            super::changed(&state, Whose::App(app)).await;
        }
        Ok(Json(updated))
    })
    .await
}

pub async fn delete_app(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
) -> Result<StatusCode, AppError> {
    let app = parse_id::<AppId>(&app)?;
    registry::delete(&state.pool, session.user.id, app).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_killed(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
    body: Result<Json<SetKilledRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let app = parse_id::<AppId>(&app)?;
    let Json(req) = body.map_err(json_error)?;
    require_instance_admin(&state, &session).await?;
    to_the_end(async move {
        if registry::set_killed(&state.pool, session.user.id, app, req.killed).await? {
            super::changed(&state, Whose::App(app)).await;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub async fn install(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<InstallAppRequest>, JsonRejection>,
) -> Result<Json<InstallAppResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(mut req) = body.map_err(json_error)?;
    to_the_end(async move {
        let proven = Proven::check_if_any(&state, &session, req.proof.take()).await?;
        let (key, who) = (&state.config.two_factor_key, session.signed());
        let by = (who, proven.as_ref());
        let (installation, token) =
            installs::install(&state.pool, key, by, workspace, &req).await?;
        state.members_changed(workspace);
        Ok(Json(InstallAppResponse {
            installation,
            token,
        }))
    })
    .await
}

pub async fn list_installations(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<ListInstallationsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let installations = installs::list(&state.pool, session.user.id, workspace).await?;
    Ok(Json(ListInstallationsResponse { installations }))
}

/// `GET /v1/workspaces/{id}/apps/summary`: the apps at work there, for any member.
pub async fn workspace_apps(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<WorkspaceAppsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    Ok(Json(
        directory::for_members(&state.pool, session.user.id, workspace).await?,
    ))
}

pub async fn approve(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
    body: Result<Json<Approval>, JsonRejection>,
) -> Result<Json<InstallationDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let Json(approval) = body.map_err(json_error)?;
    to_the_end(async move {
        let actor = session.user.id;
        let approved =
            installs::approve_upgrade(&state.pool, actor, installation, &approval).await?;
        super::changed(&state, Whose::Installation(installation)).await;
        Ok(Json(approved))
    })
    .await
}

pub async fn disable(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<InstallationDto>, AppError> {
    set_enabled(state, session, &installation, false).await
}

pub async fn enable(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<InstallationDto>, AppError> {
    set_enabled(state, session, &installation, true).await
}

async fn set_enabled(
    state: AppState,
    session: AuthedSession,
    installation: &str,
    enabled: bool,
) -> Result<Json<InstallationDto>, AppError> {
    let id = parse_id::<InstallationId>(installation)?;
    // Each time has every app in its channels ask again.
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        let (installation, changed) =
            installs::set_enabled(&state.pool, session.user.id, id, enabled).await?;
        if changed {
            state.members_changed(installation.workspace_id);
            super::changed(&state, Whose::Installation(id)).await;
        }
        Ok(Json(installation))
    })
    .await
}

pub async fn rotate_token(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
    body: Result<Option<Json<ProofRequest>>, JsonRejection>,
) -> Result<Json<BotTokenResponse>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let proof = proof_in(body)?;
    to_the_end(async move {
        let proven = Proven::check(&state, &session, proof).await?;
        let key = &state.config.two_factor_key;
        let (token, another_holder) =
            installs::rotate_token(&state.pool, key, &proven, installation).await?;
        // The bot is kept out with whoever holds its token: it may be in other channels now.
        if let Some(workspace) = another_holder {
            state.members_changed(workspace);
        }
        super::changed(&state, Whose::Installation(installation)).await;
        Ok(Json(BotTokenResponse { token }))
    })
    .await
}

pub async fn uninstall(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<StatusCode, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    to_the_end(async move {
        let (workspace, bot, panels) =
            installs::uninstall(&state.pool, session.signed(), installation).await?;
        // Like removing a member: anything the bot had open loses what it could read.
        state.access_changed(&[bot]).await;
        state.members_changed(workspace);
        crate::games::seats::leave_gone(&state).await;
        panels::tell_gone(&state, panels, PanelGone::Stopped);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `?before=&errors=` on `GET /v1/apps/{id}/log`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogQuery {
    pub before: Option<i64>,
    #[serde(default)]
    pub errors: bool,
}

/// `GET /v1/apps/{id}/log`: its developer reads its log, newest first; `404` to anyone
/// else.
pub async fn app_log(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
    query: Result<Query<LogQuery>, QueryRejection>,
) -> Result<Json<AppLogResponse>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    app_log::page(&state.pool, session.user.id, app, q.before, q.errors)
        .await
        .map(Json)
}

/// `GET /v1/apps/{id}/installations`: where its developer's app is installed; `404` to
/// anyone else.
pub async fn developer_installations(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
) -> Result<Json<DeveloperInstallationsResponse>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    let installations = installs::for_developer(&state.pool, session.user.id, app).await?;
    Ok(Json(DeveloperInstallationsResponse { installations }))
}

/// `POST /v1/apps/{id}/webhook-secret`: its developer gets a new webhook secret, shown
/// this once; the old one signs beside it for a day.
pub async fn rotate_webhook_secret(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
) -> Result<Json<WebhookSecretResponse>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    secrets::rotate(
        &state.pool,
        &state.config.two_factor_key,
        session.user.id,
        app,
    )
    .await
    .map(Json)
}

/// `DELETE /v1/apps/{id}/webhook-secret/previous`: its developer ends the overlap now.
pub async fn end_webhook_secret_overlap(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
) -> Result<StatusCode, AppError> {
    let app = parse_id::<AppId>(&app)?;
    secrets::end_overlap(&state.pool, session.user.id, app).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/installations/{id}/test-event`: its app's developer, or its workspace's
/// managers, send it an `app.ping`.
pub async fn test_event(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<StatusCode, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    installs::test_event(&state, session.user.id, installation).await?;
    Ok(StatusCode::ACCEPTED)
}

/// `PUT /v1/apps/{id}/webhook`: the developer sets or clears where events go. Setting it takes
/// their password.
pub async fn set_webhook(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
    body: Result<Json<SetWebhookRequest>, JsonRejection>,
) -> Result<Json<WebhookDto>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    let Json(req) = body.map_err(json_error)?;
    let to = match &req.url {
        Some(url) => Some((&**url, Proven::check(&state, &session, req.proof).await?)),
        None => None,
    };
    let url = registry::set_webhook(
        &state.pool,
        &state.config.two_factor_key,
        session.signed(),
        app,
        to.as_ref().map(|(url, proven)| (*url, proven)),
        state.config.delivery.development,
    )
    .await?;
    Ok(Json(WebhookDto { url }))
}

/// `GET /v1/bot/me`: the bot, by its token.
pub async fn bot_me(
    State(state): State<AppState>,
    EvenStopped(bot): EvenStopped,
) -> Result<Json<BotSelfDto>, AppError> {
    api::me(&state, &bot).map(Json)
}

/// `DELETE /v1/bot/token`: the token it asks with ends. For agents too.
pub async fn bot_gives_up_token(
    State(state): State<AppState>,
    EvenStopped(bot): EvenStopped,
) -> Result<StatusCode, AppError> {
    to_the_end(async move { tokens::give_up(&state, &bot).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/bot/members`.
pub async fn bot_members(
    State(state): State<AppState>,
    bot: BotPrincipal,
) -> Result<Json<BotMembersResponse>, AppError> {
    api::members(&state, &bot).await.map(Json)
}

/// `POST /v1/bot/channels/{id}/readers`.
pub async fn bot_readers(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(channel): Path<String>,
    body: Result<Json<BotReadersRequest>, JsonRejection>,
) -> Result<Json<BotReadersResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    api::readers(&state, &bot, channel, req.ids).await.map(Json)
}

/// `GET /v1/bot/channels/{id}/messages`.
pub async fn bot_history(
    State(state): State<AppState>,
    EvenStopped(bot): EvenStopped,
    features: ClientFeatures,
    Path(channel): Path<String>,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> Result<Json<BotHistoryResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let page = (q.page()?, q.limit());
    api::history(&state, &bot, channel, page, &features)
        .await
        .map(Json)
}

/// `POST /v1/bot/channels/{id}/messages`.
pub async fn bot_post(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(channel): Path<String>,
    body: Result<Json<BotPostRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<BotMessageDto>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let (status, message) = api::post(&state, &bot, channel, req).await?;
    Ok((status, Json(message)))
}

/// `PATCH /v1/bot/channels/{id}/messages/{message}`.
pub async fn bot_edit(
    State(state): State<AppState>,
    EvenStopped(bot): EvenStopped,
    Path((channel, message)): Path<(String, String)>,
    body: Result<Json<BotEditRequest>, JsonRejection>,
) -> Result<Json<BotMessageDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let Json(req) = body.map_err(json_error)?;
    api::edit(&state, &bot, channel, message, req)
        .await
        .map(Json)
}

/// `POST /v1/bot/channels/{id}/typing`: an agent is at work on an answer. For agents alone.
pub async fn bot_typing(
    State(state): State<AppState>,
    AgentOrBot(bot): AgentOrBot,
    Path(channel): Path<String>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    api::typing(&state, &bot, channel).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/bot/channels/{id}/messages/{message}`.
pub async fn bot_delete(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path((channel, message)): Path<(String, String)>,
) -> Result<Json<BotMessageDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    api::delete(&state, &bot, channel, message).await.map(Json)
}

/// `PUT /v1/bot/channels/{id}/messages/{message}/reactions/{emoji}`.
pub async fn bot_react(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(path): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    bot_reaction(state, bot, path, true).await
}

/// `DELETE /v1/bot/channels/{id}/messages/{message}/reactions/{emoji}`.
pub async fn bot_unreact(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(path): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    bot_reaction(state, bot, path, false).await
}

async fn bot_reaction(
    state: AppState,
    bot: BotPrincipal,
    (channel, message, emoji): (String, String, String),
    on: bool,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    api::react(&state, &bot, channel, message, &emoji, on).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/channels/{id}/commands`: the slash commands you may use there.
pub async fn channel_commands(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<Json<CommandsResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    interactions::commands(&state, session.user.id, channel)
        .await
        .map(Json)
}

/// `POST /v1/channels/{id}/interactions`: use a command, or a bot message's button or
/// select.
pub async fn interact(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<InteractRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<InteractResponse>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let started = interactions::interact(&state, &session.user, channel, req).await?;
    Ok((StatusCode::ACCEPTED, Json(started)))
}

/// `GET /v1/channels/{id}/interactions/{interaction_id}`: what became of your own use of an app
/// there.
pub async fn interaction_outcome(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, id)): Path<(String, String)>,
) -> Result<Json<InteractionOutcome>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let id = parse_id::<InteractionId>(&id)?;
    let outcome = interactions::outcome(&state, session.user.id, channel, id).await?;
    Ok(Json(outcome))
}

/// `POST /v1/bot/interactions/{id}/answer`.
pub async fn bot_answer(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(id): Path<String>,
    body: Result<Json<BotAnswerRequest>, JsonRejection>,
) -> Result<Json<BotAnswerResponse>, AppError> {
    let id = parse_id::<InteractionId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    interactions::answer(&state, &bot, id, req).await.map(Json)
}

/// `PUT /v1/bot/channels/{id}/widgets/{widget_id}`: what the bot's widget shows there.
pub async fn bot_set_widget(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path((channel, widget)): Path<(String, String)>,
    body: Result<Json<SetWidgetRequest>, JsonRejection>,
) -> Result<Json<WidgetDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    widgets::set(&state, &bot, channel, &widget, req)
        .await
        .map(Json)
}

/// `DELETE /v1/bot/channels/{id}/widgets/{widget_id}`.
pub async fn bot_clear_widget(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path((channel, widget)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    widgets::clear(&state, &bot, channel, &widget).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/bot/panels`: where people added the bot's panels.
pub async fn bot_panels(
    State(state): State<AppState>,
    bot: BotPrincipal,
) -> Result<Json<BotPanelsResponse>, AppError> {
    panels::of_bot(&state, &bot).await.map(Json)
}

/// `PUT /v1/bot/channels/{id}/panels/{panel_id}`: the page as it is now. Counted before
/// it's read, so a bot that sends the wrong thing over and over costs little.
pub async fn bot_set_panel(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path((channel, panel)): Path<(String, String)>,
    req: Request,
) -> Result<Json<SetPanelResponse>, AppError> {
    api::count(&state, &bot, Use::Panel)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(body) = Json::from_request(req, &state).await.map_err(json_error)?;
    to_the_end(async move { panels::set(&state, &bot, channel, &panel, &body).await })
        .await
        .map(Json)
}

/// `DELETE /v1/bot/channels/{id}/panels/{panel_id}`: nothing is on it now; it stays.
pub async fn bot_clear_panel(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path((channel, panel)): Path<(String, String)>,
) -> Result<Json<ClearPanelResponse>, AppError> {
    api::count(&state, &bot, Use::Panel)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    to_the_end(async move { panels::clear(&state, &bot, channel, &panel).await })
        .await
        .map(Json)
}

/// `POST /v1/bot/channels/{id}/panels/{panel_id}/lines/{sheet}`: lines for those who look.
/// Counted before they're read, as pages are.
pub async fn bot_send_lines(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path((channel, panel, sheet)): Path<(String, String, String)>,
    req: Request,
) -> Result<StatusCode, AppError> {
    api::count(&state, &bot, Use::Lines)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let body = Bytes::from_request(req, &state).await;
    let body = body.map_err(|e| match e.status() {
        StatusCode::PAYLOAD_TOO_LARGE => AppError::PayloadTooLarge,
        _ => AppError::InvalidRequest(e.body_text()),
    })?;
    let sent = serde_json::from_slice(&body)
        .map_err(|e| AppError::InvalidRequest(format!("this isn't {{\"lines\": [ ]}}: {e}")))?;
    panels::send_lines(&state, &bot, channel, (&panel, &sheet), sent, body.len()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/bot/storage/{key}`: what the bot keeps there.
pub async fn bot_stored(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(key): Path<String>,
) -> Result<Json<StoredValueDto>, AppError> {
    storage::get(&state, &bot, &key).await.map(Json)
}

/// `PUT /v1/bot/storage/{key}`: keep a value there.
pub async fn bot_store(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(key): Path<String>,
    body: Result<Json<PutStorageRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    storage::put(&state, &bot, &key, &req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/bot/storage/{key}`: keep nothing there.
pub async fn bot_forget(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(key): Path<String>,
) -> Result<StatusCode, AppError> {
    storage::delete(&state, &bot, &key).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/channels/{id}/widgets`: the apps' widgets you see there.
pub async fn channel_widgets(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<Json<WidgetsResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    widgets::list(&state, session.user.id, channel)
        .await
        .map(Json)
}

/// `GET /v1/channels/{id}/panels`: the apps' panels you see there, or may take out.
pub async fn channel_panels(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<Json<PanelsResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    panels::list(&state, session.user.id, channel)
        .await
        .map(Json)
}

/// `GET /v1/channels/{id}/panels/available`: those you may add there.
pub async fn available_panels(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<Json<AvailablePanelsResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    panels::available(&state, session.user.id, channel)
        .await
        .map(Json)
}

/// `POST /v1/channels/{id}/panels`: put one there, for everyone or to try.
pub async fn add_panel(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<AddPanelRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<PanelDto>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    let actor = session.user.id;
    let added = to_the_end(async move { panels::add(&state, actor, channel, req).await }).await?;
    Ok((StatusCode::CREATED, Json(added)))
}

/// The `rev` of the page the reader has.
#[derive(Debug, Deserialize)]
pub struct HasPage {
    rev: Option<u64>,
}

/// `GET /v1/channels/{id}/panels/{installation}/{panel_id}`: its page, unless you have it.
pub async fn panel_page(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, installation, panel)): Path<(String, String, String)>,
    query: Result<Query<HasPage>, QueryRejection>,
) -> Result<Json<PanelAnswer>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let panel = (parse_id::<InstallationId>(&installation)?, panel.as_str());
    let Query(has) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let reader = (session.user.id, session.session_id);
    panels::page(&state, reader, channel, panel, has.rev)
        .await
        .map(Json)
}

/// The panel a path names.
fn place(channel: &str, installation: &str, panel: String) -> Result<Place, AppError> {
    Ok(Place {
        channel: parse_id(channel)?,
        installation: parse_id(installation)?,
        panel,
    })
}

/// `GET /v1/channels/{id}/panels/{installation}/{panel_id}/lines/{sheet}`: look at a live sheet,
/// and get what you don't have of it.
pub async fn panel_lines(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, installation, panel, sheet)): Path<(String, String, String, String)>,
    query: Result<Query<panels::Has>, QueryRejection>,
) -> Result<Json<LinesAnswer>, AppError> {
    speaks_live_lines(features)?;
    let place = place(&channel, &installation, panel)?;
    let Query(has) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let device = (session.user.id, session.session_id);
    // To its end: whoever is let in is asked about once more.
    to_the_end(async move { panels::look_at_lines(&state, device, place, &sheet, has).await })
        .await
        .map(Json)
}

/// `DELETE` there: you turned away from it.
pub async fn leave_panel_lines(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, installation, panel, sheet)): Path<(String, String, String, String)>,
) -> Result<StatusCode, AppError> {
    speaks_live_lines(features)?;
    let place = place(&channel, &installation, panel)?;
    panels::leave_lines(&state, session.session_id, place, &sheet);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT` there: who may look at it.
pub async fn open_panel_lines(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, installation, panel, sheet)): Path<(String, String, String, String)>,
    body: Result<Json<OpenLinesRequest>, JsonRejection>,
) -> Result<Json<PanelDto>, AppError> {
    speaks_live_lines(features)?;
    let place = place(&channel, &installation, panel)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move { panels::open_lines(&state, actor, place, &sheet, req).await })
        .await
        .map(Json)
}

fn speaks_live_lines(features: ClientFeatures) -> Result<(), AppError> {
    match features.live_lines {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `PATCH /v1/channels/{id}/panels/{installation}/{panel_id}`: show everyone what you try.
pub async fn change_panel(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, installation, panel)): Path<(String, String, String)>,
    body: Result<Json<ChangePanelRequest>, JsonRejection>,
) -> Result<Json<PanelDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let installation = parse_id::<InstallationId>(&installation)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(
        async move { panels::change(&state, actor, channel, (installation, &panel), req).await },
    )
    .await
    .map(Json)
}

/// `DELETE /v1/channels/{id}/panels/{installation}/{panel_id}`: take it out.
pub async fn remove_panel(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, installation, panel)): Path<(String, String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let installation = parse_id::<InstallationId>(&installation)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move {
        panels::remove(&state, actor, channel, (installation, &panel)).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
