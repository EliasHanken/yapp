//! What a sender's `POST` to a webhook goes through: the operator's switch, the URL's
//! token, the limits, then a post through [`crate::chat`] as the webhook's bot. Nothing
//! here logs a token, a secret or a body.

use sqlx::{FromRow, PgPool};
use subtle::ConstantTimeEq as _;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, UserId, WebhookId, WorkspaceId};
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::auth::token_hash;
use crate::chat;
use crate::error::AppError;
use crate::messaging::Content;
use crate::two_factor::sealed::{NONCE_BYTES, Sealed};

/// A webhook whose URL checked out.
pub struct Hook {
    pub id: WebhookId,
    pub workspace: WorkspaceId,
    pub channel: ChannelId,
    pub bot: UserId,
    sealed: Sealed,
}

#[derive(FromRow)]
struct HookRow {
    workspace_id: Uuid,
    channel_id: Uuid,
    bot_id: Uuid,
    /// None once it was ended.
    token_hash: Option<Vec<u8>>,
    secret_ct: Vec<u8>,
    secret_nonce: Vec<u8>,
}

/// The operator's kill switch (`--no-incoming-webhooks`).
pub fn switched_on(state: &AppState) -> Result<(), AppError> {
    match state.config.incoming_webhooks {
        true => Ok(()),
        false => Err(AppError::Unavailable(
            "incoming webhooks are switched off on this server",
        )),
    }
}

/// The webhook `id` names, if `token` is its URL's token: compared in constant time. An
/// unknown or malformed id, a wrong token and a deleted webhook are all `NotFound`.
pub async fn find(pool: &PgPool, id: &str, token: &str) -> Result<Hook, AppError> {
    let id: WebhookId = id.parse().map_err(|_| AppError::NotFound)?;
    let row: Option<HookRow> = sqlx::query_as(
        "SELECT workspace_id, channel_id, bot_id, token_hash, secret_ct, secret_nonce \
         FROM webhooks WHERE id = $1",
    )
    .bind(id.as_uuid())
    .fetch_optional(pool)
    .await?;
    let given = token_hash(token);
    let stored = row.as_ref().and_then(|r| r.token_hash.as_deref());
    let stored = stored.unwrap_or(&[0u8; 32]);
    let matches: bool = given.ct_eq(stored).into();
    let row = match row {
        Some(row) if matches => row,
        _ => return Err(AppError::NotFound),
    };
    let nonce: [u8; NONCE_BYTES] = row.secret_nonce.try_into().map_err(|_| {
        AppError::Internal(anyhow::anyhow!("webhook {id}'s secret has a bad nonce"))
    })?;
    Ok(Hook {
        id,
        workspace: WorkspaceId::from_uuid(row.workspace_id),
        channel: ChannelId::from_uuid(row.channel_id),
        bot: UserId::from_uuid(row.bot_id),
        sealed: Sealed {
            ciphertext: row.secret_ct,
            nonce,
        },
    })
}

impl Hook {
    /// Its GitHub secret, opened.
    pub fn github_secret(&self, state: &AppState) -> Result<Vec<u8>, AppError> {
        Ok(state
            .config
            .two_factor_key
            .open_for(&super::sealed_for(self.id), &self.sealed)?)
    }

    /// Count a post against this webhook's limit and its workspace's. A post the
    /// workspace refuses isn't held against the webhook.
    pub fn count(&self, state: &AppState) -> Result<(), AppError> {
        let limited = |r: crate::auth::RetryAfter| AppError::RateLimited {
            retry_after_s: r.0,
            limit: Some(RateLimitKind::Webhooks),
        };
        let own = format!("webhook:{}", self.id);
        let at = state.webhook_limiter.check_at(&own).map_err(limited)?;
        let shared = format!("webhook_workspace:{}", self.workspace);
        state.webhook_workspace_limiter.check(&shared).map_err(|r| {
            state.webhook_limiter.forgive(&own, at);
            limited(r)
        })
    }

    /// Post `text` as the webhook's bot, under `key` (a new one when `None`), and mark it
    /// used.
    pub async fn post(
        &self,
        state: &AppState,
        text: &str,
        key: Option<ClientMessageId>,
    ) -> Result<(), AppError> {
        let content = Content::new(text, Vec::new())?;
        let key = key.unwrap_or_else(ClientMessageId::new);
        chat::post(state, self.bot, self.channel, key, content).await?;
        sqlx::query("UPDATE webhooks SET last_used_at = now() WHERE id = $1")
            .bind(self.id.as_uuid())
            .execute(&state.pool)
            .await?;
        Ok(())
    }
}
