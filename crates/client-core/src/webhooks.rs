//! Incoming webhooks (`webhooks.v1`, docs/plans/2026-12-19-webhooks.md): a workspace's
//! owner and admins make a secret URL for a channel, which GitHub, CI or a script posts
//! to. Making or renewing one answers its URL and GitHub secret this once
//! ([`NewWebhook`]); nothing here logs or keeps them.

use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, WebhookId, WorkspaceId};
use yapp_protocol::webhooks::{
    CreateWebhookRequest, WebhookCreatedResponse, WebhookDto, WebhooksResponse,
};

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};
use crate::keys;
use crate::two_factor::password_error;
use yapp_protocol::keys::{Proof, ProofRequest};

/// A webhook just made or given a new URL, with what to paste elsewhere. Shown once:
/// the app holds it only while it's on screen. `Debug` shows neither secret.
#[derive(Clone, PartialEq, Eq)]
pub struct NewWebhook {
    pub webhook: WebhookDto,
    /// Where a script posts `{"text": …}`.
    pub url: String,
    /// The Payload URL for GitHub.
    pub github_url: String,
    /// The Secret for GitHub.
    pub github_secret: String,
}

impl std::fmt::Debug for NewWebhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewWebhook")
            .field("webhook", &self.webhook)
            .field("url", &"<redacted>")
            .field("github_url", &"<redacted>")
            .field("github_secret", &"<redacted>")
            .finish()
    }
}

impl ClientHandle {
    /// Whether the server has incoming webhooks (`webhooks.v1`), as of the last
    /// connection: offer them only then; false until connected once.
    pub fn server_has_webhooks(&self) -> bool {
        self.shared.server_webhooks.load(Ordering::Relaxed)
    }

    /// Asked of a server without them, nothing is sent.
    fn need_webhooks(&self) -> Result<()> {
        match self.server_has_webhooks() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// `workspace`'s webhooks, oldest first (owners and admins).
    pub async fn webhooks(&self, workspace: WorkspaceId) -> Result<Vec<WebhookDto>> {
        self.need_webhooks()?;
        let path = format!("/v1/workspaces/{workspace}/webhooks");
        let r: WebhooksResponse = self.shared.api.get_json(&path).await?;
        Ok(r.webhooks)
    }

    /// Make a webhook called `name` that posts into `channel`. `proof` as in
    /// [`install_app`](Self::install_app).
    pub async fn create_webhook(
        &self,
        workspace: WorkspaceId,
        channel: ChannelId,
        name: &str,
        proof: Option<Proof>,
    ) -> Result<NewWebhook> {
        self.need_webhooks()?;
        let body = CreateWebhookRequest {
            name: name.trim().to_owned(),
            channel_id: channel,
            proof: keys::checked(proof)?,
        };
        let path = format!("/v1/workspaces/{workspace}/webhooks");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await
            .map_err(password_error)?;
        Ok(self.shown(decode(resp).await?))
    }

    /// Give `webhook` a new URL and GitHub secret; the old ones stop at once.
    pub async fn regenerate_webhook(
        &self,
        webhook: WebhookId,
        proof: Option<Proof>,
    ) -> Result<NewWebhook> {
        self.need_webhooks()?;
        let body = ProofRequest {
            proof: keys::checked(proof)?,
        };
        let path = format!("/v1/webhooks/{webhook}/regenerate");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await
            .map_err(password_error)?;
        Ok(self.shown(decode(resp).await?))
    }

    /// Delete `webhook`: its URL stops; what it posted stays.
    pub async fn delete_webhook(&self, webhook: WebhookId) -> Result<()> {
        self.need_webhooks()?;
        let path = format!("/v1/webhooks/{webhook}");
        Ok(self.shared.api.send(reqwest::Method::DELETE, &path).await?)
    }

    /// The URLs on the server's public origin when it has one, else on the origin this
    /// app reaches it at.
    fn shown(&self, created: WebhookCreatedResponse) -> NewWebhook {
        let origin = self.shared.api.base().origin().ascii_serialization();
        NewWebhook {
            url: created.secrets.url(&origin),
            github_url: created.secrets.github_url(&origin),
            github_secret: created.secrets.github_secret,
            webhook: created.webhook,
        }
    }
}

async fn decode<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    Ok(resp
        .json()
        .await
        .map_err(|e| crate::api::ApiError::Transport(e.to_string()))?)
}
