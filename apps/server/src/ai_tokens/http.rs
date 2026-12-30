//! `/v1/account/ai-tokens` (a person's own tokens) and `/v1/workspaces/{id}/ai-tools`
//! (the switch and members' tokens, for owners and admins). All take a session; an AI
//! token is never one. Without `--mcp`, making a token and turning the switch on answer
//! `503`, while listing and revoking keep working: what only narrows never waits.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{AccessTokenId, WorkspaceId};
use yapp_protocol::ai_tokens::{
    AiTokenCreatedResponse, AiTokensResponse, AiToolsResponse, CreateAiTokenRequest,
    SetAiToolsRequest,
};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id, password_change_key};

/// `GET /v1/account/ai-tokens`.
pub async fn mine(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<AiTokensResponse>, AppError> {
    Ok(Json(super::mine(&state.pool, session.user.id).await?))
}

/// `POST /v1/account/ai-tokens`: `201` with the token, said this once.
pub async fn create(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<CreateAiTokenRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<AiTokenCreatedResponse>), AppError> {
    super::switched_on(&state)?;
    let Json(req) = body.map_err(json_error)?;
    let new = super::NewToken::check(&req)?;
    // A password guess, limited like changing the password, on the same key: a stolen
    // session can't use this route as an oracle either.
    state
        .login_limiter
        .check(&password_change_key(&session))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    let made = super::create(
        &state.pool,
        &state.config.two_factor_key,
        session.user.id,
        new,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(made)))
}

/// `DELETE /v1/account/ai-tokens/{id}`.
pub async fn revoke(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<AccessTokenId>(&id)?;
    super::revoke_own(&state.pool, session.user.id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/account/ai-tokens`: every one of yours.
pub async fn revoke_all(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<StatusCode, AppError> {
    super::revoke_all_own(&state.pool, session.user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/workspaces/{id}/ai-tools`.
pub async fn tools(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<AiToolsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    Ok(Json(
        super::workspace_tools(&state.pool, session.user.id, workspace).await?,
    ))
}

/// `PUT /v1/workspaces/{id}/ai-tools`.
pub async fn set_tools(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<SetAiToolsRequest>, JsonRejection>,
) -> Result<Json<AiToolsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    if req.enabled {
        super::switched_on(&state)?;
    }
    let now = super::set_enabled(&state.pool, session.user.id, workspace, req.enabled).await?;
    if !req.enabled {
        (state.bot_gateways).agents_look_again(|_, place| place == workspace);
    }
    Ok(Json(now))
}

/// `DELETE /v1/workspaces/{id}/ai-tools/tokens/{token}`.
pub async fn revoke_member_token(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let id = parse_id::<AccessTokenId>(&id)?;
    super::revoke_as_manager(&state.pool, session.user.id, workspace, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
