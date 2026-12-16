//! Apps from the client (M3, ADR-0016): registering an app from its manifest and
//! uploading new versions (instance admins, its developer), and installing it into a
//! workspace, approving an upgrade or rotating its bot's token (the workspace's owner
//! and admins). `yapp-cli app install` uses these; the admin page (slice 8) will too.
//!
//! The webhook secret and the bot token come back once, in responses whose `Debug` is
//! redacted; what to do with them is the caller's to decide.

use yapp_domain::{AppId, InstallationId, WorkspaceId};
use yapp_protocol::apps::{
    AppDto, Approval, BotTokenResponse, InstallAppRequest, InstallAppResponse, InstallationDto,
    ListAppsResponse, ListInstallationsResponse, ManifestUpload, RegisterAppResponse,
};

use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::error::Result;

impl ClientHandle {
    /// Register an app from its `yapp-app.toml` (instance admins). The answer holds its
    /// webhook secret, shown this once.
    pub async fn register_app(&self, manifest: &str) -> Result<RegisterAppResponse> {
        let body = ManifestUpload {
            manifest: manifest.to_owned(),
        };
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, "/v1/apps", &body)
            .await?;
        decode(resp).await
    }

    /// The apps you registered.
    pub async fn my_apps(&self) -> Result<Vec<AppDto>> {
        let r: ListAppsResponse = self.shared.api.get_json("/v1/apps").await?;
        Ok(r.apps)
    }

    /// Upload a new version of your app `app`; it must be strictly higher.
    pub async fn upload_app_version(&self, app: AppId, manifest: &str) -> Result<AppDto> {
        let body = ManifestUpload {
            manifest: manifest.to_owned(),
        };
        let path = format!("/v1/apps/{app}/versions");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await?;
        decode(resp).await
    }

    /// The apps installed in `workspace` (owners and admins).
    pub async fn installations(&self, workspace: WorkspaceId) -> Result<Vec<InstallationDto>> {
        let path = format!("/v1/workspaces/{workspace}/apps");
        let r: ListInstallationsResponse = self.shared.api.get_json(&path).await?;
        Ok(r.installations)
    }

    /// Install `app` into `workspace`, approving exactly `approval` (the version and
    /// scopes you were shown). The answer holds the bot's token, shown this once.
    pub async fn install_app(
        &self,
        workspace: WorkspaceId,
        app: AppId,
        approval: Approval,
    ) -> Result<InstallAppResponse> {
        let body = InstallAppRequest {
            app_id: app,
            approval,
        };
        let path = format!("/v1/workspaces/{workspace}/apps");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await?;
        decode(resp).await
    }

    /// Approve an installation's waiting upgrade: exactly the version and scopes shown.
    pub async fn approve_app_upgrade(
        &self,
        installation: InstallationId,
        approval: Approval,
    ) -> Result<InstallationDto> {
        let path = format!("/v1/installations/{installation}/approve");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &approval)
            .await?;
        decode(resp).await
    }

    /// A new token for an installation's bot; the old one stops working at once.
    pub async fn rotate_bot_token(&self, installation: InstallationId) -> Result<BotTokenResponse> {
        let path = format!("/v1/installations/{installation}/token");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &serde_json::json!({}))
            .await?;
        decode(resp).await
    }
}

async fn decode<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    Ok(resp
        .json()
        .await
        .map_err(|e| ApiError::Transport(e.to_string()))?)
}
