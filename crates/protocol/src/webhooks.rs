//! Incoming webhooks (`webhooks.v1`, docs/plans/2026-12-19-webhooks.md): a secret URL
//! that GitHub, a CI system or a script posts to, and whatever it sends appears in one
//! channel as a message from the webhook's bot.
//!
//! Managing them (a workspace's owner and admins):
//! - `GET /v1/workspaces/{id}/webhooks` lists them ([`WebhooksResponse`]);
//! - `POST /v1/workspaces/{id}/webhooks` ([`CreateWebhookRequest`]) makes one and answers
//!   [`WebhookCreatedResponse`], whose secrets are said this once;
//! - `POST /v1/webhooks/{id}/regenerate` ([`ProofRequest`](crate::keys::ProofRequest)) gives it a
//!   new URL and GitHub secret (the old ones stop at once), answering
//!   [`WebhookCreatedResponse`] again;
//! - `DELETE /v1/webhooks/{id}` deletes it (`204`); its messages stay.
//!
//! Sending (anyone holding the URL, no session):
//! - `POST /v1/hooks/{id}/{token}` with [`IncomingWebhookRequest`] as JSON;
//! - `POST /v1/hooks/{id}/{token}/github` with a GitHub delivery, signed with the GitHub
//!   secret (`X-Hub-Signature-256`).
//!
//! Both answer `204` once posted.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, WebhookId, WorkspaceId};

use crate::http::{Redacted, UserDto};
use crate::keys::Proof;

/// The most webhooks a workspace may have.
pub const MAX_WEBHOOKS_PER_WORKSPACE: usize = 50;

/// One webhook, as its workspace's managers see it. Never its URL or secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookDto {
    pub id: WebhookId,
    pub workspace_id: WorkspaceId,
    /// Where it posts.
    pub channel_id: ChannelId,
    /// Its name, which is its bot's display name.
    pub name: String,
    /// The bot its messages come from.
    pub bot: UserDto,
    /// Who made it; missing if their account is gone.
    #[serde(default)]
    pub created_by: Option<UserDto>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// When it last posted; `None` if never.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_used_at: Option<OffsetDateTime>,
    /// Its address was ended: nothing posts through it until it's given a new one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_address: bool,
}

/// `GET /v1/workspaces/{id}/webhooks`: oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhooksResponse {
    pub webhooks: Vec<WebhookDto>,
}

/// Body of `POST /v1/workspaces/{id}/webhooks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateWebhookRequest {
    /// Its name: a display name's rules (one line, 1 to 64 characters, nothing hidden).
    pub name: String,
    /// A channel of the workspace, which the person making it can read.
    pub channel_id: ChannelId,
    /// Asked for ([`crate::keys`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

/// A webhook's URL and GitHub secret, said once (when it's made or regenerated) and
/// never again. Neither is logged; `Debug` shows neither.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookSecrets {
    /// `/v1/hooks/{id}/{token}`: the URL without its origin.
    pub path: String,
    /// The server's public origin (`--public-origin`), when it has one: the URL to give
    /// to others starts with it. `None`: the app uses the origin it reaches the server at.
    #[serde(default)]
    pub origin: Option<String>,
    /// What GitHub signs its deliveries with (its webhook form's Secret).
    pub github_secret: String,
}

impl WebhookSecrets {
    /// The URL to post to: on [`Self::origin`], else on `fallback_origin`.
    pub fn url(&self, fallback_origin: &str) -> String {
        let origin = self.origin.as_deref().unwrap_or(fallback_origin);
        format!("{}{}", origin.trim_end_matches('/'), self.path)
    }

    /// The URL to give GitHub.
    pub fn github_url(&self, fallback_origin: &str) -> String {
        format!("{}/github", self.url(fallback_origin))
    }
}

impl std::fmt::Debug for WebhookSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookSecrets")
            .field("path", &Redacted)
            .field("origin", &self.origin)
            .field("github_secret", &Redacted)
            .finish()
    }
}

/// Making or regenerating a webhook: it, and its secrets this once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookCreatedResponse {
    pub webhook: WebhookDto,
    pub secrets: WebhookSecrets,
}

/// What a sender posts to `/v1/hooks/{id}/{token}`. Fields it doesn't know are ignored,
/// so Slack's simplest body works; a `username` or `avatar_url` changes nothing (a
/// webhook always posts under its own name, and no reader's app fetches a sender's
/// picture).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingWebhookRequest {
    /// The message: text as people write it (Markdown, mentions), at most 4,000
    /// characters.
    pub text: String,
}
