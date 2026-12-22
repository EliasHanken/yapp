//! What the bots' process asks, on its own listener ([`crate::app::bots_router`]) under
//! the start key; and what the app asks about official apps.

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use serde::Deserialize;
use yapp_domain::InstallationId;
use yapp_protocol::apps::BotTokenResponse;
use yapp_protocol::official::{OfficialAppsResponse, OfficialInstallationsResponse};

use super::registry;
use crate::app::AppState;
use crate::apps::bot;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::parse_id;

/// How long the process waits for a change before it's answered anyway.
const WAIT: Duration = Duration::from_secs(25);
/// How often the list is read while it waits.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// A request that carries this start's key. Anything else is `401`, a person's session
/// and a bot's token included.
pub struct FromBotsProcess;

impl FromRequestParts<AppState> for FromBotsProcess {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        bot::bearer(&parts.headers)
            .filter(|key| state.bots_process.admits(key))
            .map(|_| FromBotsProcess)
            .ok_or(AppError::Unauthorized)
    }
}

#[derive(Debug, Deserialize)]
pub struct Since {
    rev: Option<String>,
}

/// `GET /v1/app/installations?rev=…`: the installations whose bots should run. `409` while
/// another process waits here ([`super::BotsProcess::asks`]).
pub async fn installations(
    State(state): State<AppState>,
    _: FromBotsProcess,
    Query(since): Query<Since>,
) -> Result<Json<OfficialInstallationsResponse>, AppError> {
    let _asking = state.bots_process.asks().ok_or(AppError::Conflict(
        "another process runs the official bots here",
    ))?;
    let until = Instant::now() + WAIT;
    loop {
        let list = registry::installations(&state.pool).await?;
        if since.rev.as_ref() != Some(&list.rev) || Instant::now() >= until {
            return Ok(Json(list));
        }
        tokio::select! {
            () = tokio::time::sleep(LOOK_EVERY) => {}
            () = state.shutdown.cancelled() => return Ok(Json(list)),
        }
    }
}

/// `POST /v1/app/installations/{id}/token`: a new token for its bot, in place of the one
/// before. `404` unless it's an official app's, and running.
pub async fn token(
    State(state): State<AppState>,
    _: FromBotsProcess,
    Path(installation): Path<String>,
) -> Result<Json<BotTokenResponse>, AppError> {
    let installation = parse_id::<InstallationId>(&installation)?;
    let token = registry::new_token(&state.pool, installation).await?;
    tracing::info!(%installation, "a new token for an official bot");
    Ok(Json(BotTokenResponse { token }))
}

/// `GET /v1/apps/official`: the official apps you may add, and whether their bots run.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<OfficialAppsResponse>, AppError> {
    Ok(Json(OfficialAppsResponse {
        running: state.bots_process.running(),
        apps: crate::apps::registry::official(&state.pool, session.user.id).await?,
    }))
}
