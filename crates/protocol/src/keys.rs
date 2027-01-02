//! What works without signing in and that you made ([`KEYS`](crate::version::KEYS)): bots' tokens,
//! codes that link a computer, webhooks' addresses, and an app's own address for events. Making one
//! takes your password, and your two-step code if you have that on, as [`Proof`]:
//! - `POST /v1/workspaces/{id}/apps`, unless the app is one of YAPP's own;
//! - `POST /v1/channels/{id}/panels/make` and `/v1/channels/{id}/bots/make`;
//! - `POST /v1/installations/{id}/link` and `/token`, and `POST /v1/webhooks/{id}/regenerate`
//!   ([`ProofRequest`]);
//! - `POST /v1/workspaces/{id}/webhooks`;
//! - `PUT /v1/apps/{id}/webhook`, unless it clears the address.
//!
//! Without it the answer is a `conflict` in words for people.
//! A wrong one is `wrong_password` or `invalid_two_factor`, and guesses count with those at
//! changing your password.
//!
//! `GET /v1/account/keys` ([`KeysResponse`]) lists what you made that works. `DELETE` ends it, with
//! no password as it only takes away: `/v1/account/keys` all of it,
//! `/v1/account/keys/bots/{installation}` and `/v1/account/keys/webhooks/{id}` one. Your agents
//! ([`crate::agents`]) are among the bots. Personal AI tokens have a page of their own
//! ([`crate::ai_tokens`]).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{InstallationId, WebhookId, WorkspaceId};

use crate::http::Redacted;

/// Your password, sent with what needs it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub password: String,
    /// Your two-step code, when two-step sign-in is on. Used up as at sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proof")
            .field("password", &Redacted)
            .field("code", &self.code.as_ref().map(|_| Redacted))
            .finish()
    }
}

/// The body where nothing but the [`Proof`] is asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

/// `GET /v1/account/keys`: the newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeysResponse {
    pub bots: Vec<BotKeyDto>,
    pub webhooks: Vec<WebhookKeyDto>,
}

/// A bot whose token you made, or that you linked a computer to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotKeyDto {
    pub installation_id: InstallationId,
    pub workspace_id: WorkspaceId,
    /// The workspace's name, while you're in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The bot's name.
    pub name: String,
    /// It's an agent of yours ([`crate::agents`]), and ending this unlinks its computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub made_at: OffsetDateTime,
    /// When the bot was last heard, with this token or one before.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub heard_at: Option<OffsetDateTime>,
    /// The computer you linked, as it calls itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
}

/// A webhook you made, or gave its address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookKeyDto {
    pub webhook_id: WebhookId,
    pub workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub name: String,
    /// Where it posts, while you can read that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// Since when it has this address.
    #[serde(with = "time::serde::rfc3339")]
    pub made_at: OffsetDateTime,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_used_at: Option<OffsetDateTime>,
}
