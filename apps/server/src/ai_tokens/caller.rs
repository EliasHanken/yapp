//! [`AiTokenCaller`]: the one way a personal AI token is read, for `/v1/mcp` (slice 7).
//!
//! Confinement goes both ways by construction. This extractor reads only
//! `access_tokens`, after a `yapp_mcp_` prefix check, so a session or bot token is no
//! token here. Sessions ([`crate::auth::authenticate`], `yapp_s_`, `sessions`) and bots
//! ([`crate::apps::bot::authenticate`], `bot_tokens`) never read `access_tokens`, so an AI
//! token is no token anywhere else, the gateway included.

use axum::extract::FromRequestParts;
use axum::http::header;
use axum::http::request::Parts;
use uuid::Uuid;
use yapp_domain::{AccessTokenId, UserId, WorkspaceId};
use yapp_protocol::ai_tokens::{AiScope, TOKEN_PREFIX};
use yapp_protocol::http::UserDto;

use crate::app::AppState;
use crate::auth::{RetryAfter, token_hash};
use crate::client_addr::Client;
use crate::error::AppError;
use crate::profiles::user_dto;

/// Whom a personal AI token acts for, checked on this request: the token is live, its
/// person's account isn't deleted, the operator's switch and the workspace's are on, and
/// the person has been a member since before the token was made. Nothing is cached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiTokenCaller {
    pub token: AccessTokenId,
    pub user: UserDto,
    /// The one workspace the token reads.
    pub workspace: WorkspaceId,
    /// Always holds [`AiScope::ChannelsRead`].
    pub scopes: Vec<AiScope>,
    pub private_channels: bool,
}

impl AiTokenCaller {
    pub fn user_id(&self) -> UserId {
        self.user.id
    }

    pub fn may(&self, scope: AiScope) -> bool {
        self.scopes.contains(&scope)
    }
}

type Found = (
    Uuid,
    Uuid,
    Vec<String>,
    bool,
    Uuid,
    String,
    String,
    Option<Uuid>,
);

/// The live token whose hash is `hash`, with every condition on its use, in one query.
const FIND: &str = "SELECT t.id, t.workspace_id, t.scopes, t.private_channels, \
     u.id, u.username, u.display_name, u.avatar_id \
     FROM access_tokens t JOIN users u ON u.id = t.user_id \
     JOIN workspaces w ON w.id = t.workspace_id \
     JOIN memberships m ON m.workspace_id = t.workspace_id AND m.user_id = t.user_id \
     WHERE t.token_hash = $1 AND t.revoked_at IS NULL AND t.expires_at > now() \
     AND u.deleted_at IS NULL AND u.kind = 'person' AND w.ai_tools_enabled \
     AND m.created_at < t.created_at";

impl FromRequestParts<AppState> for AiTokenCaller {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        super::switched_on(state)?;
        // MCP clients aren't browsers: refusing any request a browser marks closes the
        // cross-site and DNS-rebinding paths (ADR-0020 §2).
        if parts.headers.contains_key(header::ORIGIN) {
            return Err(AppError::Forbidden);
        }
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|t| t.starts_with(TOKEN_PREFIX));
        let found: Option<Found> = match token {
            Some(token) => {
                sqlx::query_as(FIND)
                    .bind(token_hash(token))
                    .fetch_optional(&state.pool)
                    .await?
            }
            None => None,
        };
        let Some((id, workspace, scopes, private_channels, uid, username, name, avatar)) = found
        else {
            // Only failed lookups are limited, and counted, per address: a token that
            // works always passes, so others' mistakes behind a shared address (a NAT, a
            // tailnet) never lock it out. With 256-bit tokens guessing is hopeless; this
            // keeps the noise down.
            let client = Client::from_request_parts(parts, state).await?;
            let key = format!("ai-token:{}", client.limit_key());
            state
                .ai_token_failures
                .check(&key)
                .map_err(|r: RetryAfter| AppError::RateLimited {
                    retry_after_s: r.0,
                    limit: None,
                })?;
            return Err(AppError::Unauthorized);
        };
        // Last use to the minute: one write a minute per token, not one per call.
        sqlx::query(
            "UPDATE access_tokens SET last_used_at = now() WHERE id = $1 \
             AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
        )
        .bind(id)
        .execute(&state.pool)
        .await?;
        Ok(AiTokenCaller {
            token: AccessTokenId::from_uuid(id),
            user: user_dto(uid, username, name, avatar, false),
            workspace: WorkspaceId::from_uuid(workspace),
            scopes: scopes.iter().map(|s| AiScope::from_stored(s)).collect(),
            private_channels,
        })
    }
}
