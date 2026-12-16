//! HTTP handlers for apps, installations and the bot's own endpoint. Authorization is in
//! [`super::registry`] and [`super::installs`]; handlers authenticate and translate.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use yapp_domain::{AppId, InstallationId, WorkspaceId};
use yapp_protocol::apps::{
    AppDto, Approval, BotSelfDto, BotTokenResponse, InstallAppRequest, InstallAppResponse,
    InstallationDto, ListAppsResponse, ListInstallationsResponse, ManifestUpload,
    RegisterAppResponse, SetKilledRequest,
};

use crate::app::AppState;
use crate::apps::bot::{self, BotPrincipal};
use crate::apps::{installs, registry};
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id, require_instance_admin};

impl FromRequestParts<AppState> for BotPrincipal {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let token = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(AppError::Unauthorized)?;
        bot::authenticate(&state.pool, token).await
    }
}

pub async fn register(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<ManifestUpload>, JsonRejection>,
) -> Result<Json<RegisterAppResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let (app, webhook_secret) =
        registry::register(&state.pool, session.user.id, &req.manifest).await?;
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

pub async fn get_app(
    State(state): State<AppState>,
    _session: AuthedSession,
    Path(app): Path<String>,
) -> Result<Json<AppDto>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    Ok(Json(registry::get(&state.pool, app).await?))
}

pub async fn upload(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(app): Path<String>,
    body: Result<Json<ManifestUpload>, JsonRejection>,
) -> Result<Json<AppDto>, AppError> {
    let app = parse_id::<AppId>(&app)?;
    let Json(req) = body.map_err(json_error)?;
    Ok(Json(
        registry::upload(&state.pool, session.user.id, app, &req.manifest).await?,
    ))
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
    registry::set_killed(&state.pool, session.user.id, app, req.killed).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn install(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<InstallAppRequest>, JsonRejection>,
) -> Result<Json<InstallAppResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let (installation, token) =
        installs::install(&state.pool, session.user.id, workspace, &req).await?;
    Ok(Json(InstallAppResponse {
        installation,
        token,
    }))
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

pub async fn approve(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
    body: Result<Json<Approval>, JsonRejection>,
) -> Result<Json<InstallationDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let Json(approval) = body.map_err(json_error)?;
    Ok(Json(
        installs::approve_upgrade(&state.pool, session.user.id, installation, &approval).await?,
    ))
}

pub async fn disable(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<InstallationDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    Ok(Json(
        installs::set_enabled(&state.pool, session.user.id, installation, false).await?,
    ))
}

pub async fn enable(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<InstallationDto>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    Ok(Json(
        installs::set_enabled(&state.pool, session.user.id, installation, true).await?,
    ))
}

pub async fn rotate_token(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<Json<BotTokenResponse>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let token = installs::rotate_token(&state.pool, session.user.id, installation).await?;
    Ok(Json(BotTokenResponse { token }))
}

pub async fn uninstall(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(installation): Path<String>,
) -> Result<StatusCode, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let bot = installs::uninstall(&state.pool, session.user.id, installation).await?;
    // Like removing a member: anything the bot had open loses what it could read.
    state.access_changed(&[bot]).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/bot/me`: the bot, by its token.
pub async fn bot_me(bot: BotPrincipal) -> Json<BotSelfDto> {
    Json(bot.to_dto())
}
