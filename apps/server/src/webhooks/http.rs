//! Webhook routes: managing them (a session), and the hooks senders post to (no
//! session: the URL is the credential). The hooks' paths carry a token, which no log
//! here or in the proxy (`log_skip /v1/hooks/*`) ever holds.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, JsonRejection};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use yapp_domain::{ClientMessageId, WebhookId, WorkspaceId};
use yapp_protocol::keys::ProofRequest;
use yapp_protocol::webhooks::{
    CreateWebhookRequest, IncomingWebhookRequest, WebhookCreatedResponse, WebhooksResponse,
};

use super::github;
use super::incoming::{self, Hook};
use crate::account::{Proven, proof_in};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// The largest body the plain hook takes.
pub const MAX_BODY_BYTES: usize = crate::app::MAX_REQUEST_BYTES;
/// The largest body the GitHub hook takes: pushes run to hundreds of KiB.
pub const MAX_GITHUB_BODY_BYTES: usize = 1024 * 1024;

fn sealing(state: &AppState) -> super::Sealing<'_> {
    super::Sealing {
        key: &state.config.two_factor_key,
        origin: state.config.public_origin.as_deref(),
    }
}

/// `GET /v1/workspaces/{id}/webhooks`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<WebhooksResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let webhooks = super::list(&state.pool, session.user.id, workspace).await?;
    Ok(Json(WebhooksResponse { webhooks }))
}

/// `POST /v1/workspaces/{id}/webhooks`: `201` with its secrets, this once.
pub async fn create(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<CreateWebhookRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<WebhookCreatedResponse>), AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(mut req) = body.map_err(json_error)?;
    // A webhook's posts carry the Bot badge too, so its name mustn't pass for one of ours.
    if let Some(name) = state.config.official_bots.named_in(&req.name) {
        return Err(AppError::InvalidRequest(format!(
            "that reads like {name}, a bot that comes with YAPP: pick another name"
        )));
    }
    let proven = Proven::check(&state, &session, req.proof.take()).await?;
    let created = super::create(&state.pool, sealing(&state), &proven, workspace, &req).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `POST /v1/webhooks/{id}/regenerate`: a new URL and GitHub secret, this once.
pub async fn regenerate(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Option<Json<ProofRequest>>, JsonRejection>,
) -> Result<Json<WebhookCreatedResponse>, AppError> {
    let id = parse_id::<WebhookId>(&id)?;
    let proof = proof_in(body)?;
    to_the_end(async move {
        let proven = Proven::check(&state, &session, proof).await?;
        let renewed = super::regenerate(&state.pool, sealing(&state), &proven, id).await?;
        // Its bot is kept out with whoever holds the address: it may be in its channel now, or
        // not any more.
        state.members_changed(renewed.webhook.workspace_id);
        Ok(Json(renewed))
    })
    .await
}

/// `DELETE /v1/webhooks/{id}`.
pub async fn delete(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<WebhookId>(&id)?;
    to_the_end(async move {
        let bot = super::delete(&state.pool, session.signed(), id).await?;
        // Like removing a member: anything the bot had open loses what it could read.
        state.access_changed(&[bot]).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

fn body_error(r: BytesRejection) -> AppError {
    if r.status() == StatusCode::PAYLOAD_TOO_LARGE {
        AppError::PayloadTooLarge
    } else {
        AppError::InvalidRequest(r.body_text())
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
}

/// The switch, then the URL: what both hooks check before reading anything sent.
async fn hook(state: &AppState, id: &str, token: &str) -> Result<Hook, AppError> {
    incoming::switched_on(state)?;
    incoming::find(&state.pool, id, token).await
}

/// `POST /v1/hooks/{id}/{token}`: post [`IncomingWebhookRequest`]'s text.
pub async fn post(
    State(state): State<AppState>,
    Path((id, token)): Path<(String, String)>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<StatusCode, AppError> {
    let hook = hook(&state, &id, &token).await?;
    let body = body.map_err(body_error)?;
    if !is_json(&headers) {
        return Err(AppError::UnsupportedMediaType(
            "send JSON (Content-Type: application/json) like {\"text\": \"…\"}",
        ));
    }
    let req: IncomingWebhookRequest = serde_json::from_slice(&body)
        .map_err(|e| AppError::InvalidRequest(format!("not a webhook message: {e}")))?;
    hook.count(&state)?;
    hook.post(&state, &req.text, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/hooks/{id}/{token}/github`: a GitHub delivery, signed with the webhook's
/// GitHub secret. Events we don't show (and `ping`) are answered without a post.
pub async fn post_github(
    State(state): State<AppState>,
    Path((id, token)): Path<(String, String)>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<StatusCode, AppError> {
    let hook = hook(&state, &id, &token).await?;
    let body = body.map_err(body_error)?;
    let signature = headers
        .get(github::SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok());
    if !github::signed(&hook.github_secret(&state)?, &body, signature) {
        return Err(AppError::Unauthorized);
    }
    if !is_json(&headers) {
        return Err(AppError::UnsupportedMediaType(
            "choose Content type: application/json in GitHub's webhook settings",
        ));
    }
    let event = headers
        .get(github::EVENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let text = github::message(event, &body)
        .map_err(|e| AppError::InvalidRequest(format!("not a GitHub {event} delivery: {e}")))?;
    let Some(text) = text else {
        return Ok(StatusCode::NO_CONTENT);
    };
    // GitHub sends a delivery again with the same id: then it posts once.
    let key = headers
        .get(github::DELIVERY_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<uuid::Uuid>().ok())
        .map(ClientMessageId::from_uuid);
    hook.count(&state)?;
    hook.post(&state, &text, key).await?;
    Ok(StatusCode::NO_CONTENT)
}
