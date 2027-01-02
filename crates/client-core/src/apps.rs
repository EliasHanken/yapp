//! Apps from the client (M3, ADR-0016): registering an app from its manifest and
//! uploading new versions (instance admins, its developer), and installing it into a
//! workspace, approving an upgrade, disabling, enabling or uninstalling it, or rotating
//! its bot's token (the workspace's owner and admins); and, for any member, the apps at
//! work in a workspace. `yapp-cli app install`, the desktop's Apps settings page and
//! its member lists use these.
//!
//! The webhook secret and the bot token come back once, in responses whose `Debug` is
//! redacted; what to do with them is the caller's to decide.

use std::sync::atomic::Ordering;

use yapp_domain::{AppId, InstallationId, WorkspaceId};
use yapp_protocol::apps::{
    AppDto, Approval, BotTokenResponse, InstallAppRequest, InstallAppResponse, InstallationDto,
    ListAppsResponse, ListInstallationsResponse, ManifestUpload, RegisterAppResponse,
    WorkspaceAppsResponse,
};
use yapp_protocol::official::OfficialAppsResponse;

use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};
use crate::keys;
use crate::two_factor::password_error;
use yapp_protocol::keys::{Proof, ProofRequest};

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

    /// The app registered under the manifest id `manifest_id` (`com.example.poll`), to
    /// review before installing it. Its developer, instance admins and workspaces'
    /// owners and admins may look; to anyone else it isn't there.
    pub async fn app_by_manifest_id(&self, manifest_id: &str) -> Result<AppDto> {
        let path = format!("/v1/apps/lookup/{}", path_segment(manifest_id));
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Whether the server has YAPP's official bots (`official_apps.v1`), as of the last
    /// connection: offer them only then; false until connected once.
    pub fn server_has_official_apps(&self) -> bool {
        self.shared.server_official_apps.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server has them, for an app's tests
    /// with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_official_apps(&self, has: bool) {
        self.shared
            .server_official_apps
            .store(has, Ordering::Relaxed);
    }

    /// The official apps you may add to a workspace, and whether their bots run
    /// ([`Self::server_has_official_apps`]).
    pub async fn official_apps(&self) -> Result<OfficialAppsResponse> {
        if !self.server_has_official_apps() {
            return Err(ClientError::ServerOutdated);
        }
        Ok(self.shared.api.get_json("/v1/apps/official").await?)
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

    /// The apps at work in `workspace`, as any member sees them: what each is, who
    /// added it and what it may do, never how it's run. And which bots are YAPP's own.
    pub async fn workspace_apps(&self, workspace: WorkspaceId) -> Result<WorkspaceAppsResponse> {
        let path = format!("/v1/workspaces/{workspace}/apps/summary");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Install `app` into `workspace`, approving exactly `approval` (the version, scopes and
    /// actions you were shown). The answer holds the bot's token, shown this once. `proof` is asked
    /// for with [`server_has_keys`](Self::server_has_keys), unless it's one of YAPP's own.
    pub async fn install_app(
        &self,
        workspace: WorkspaceId,
        app: AppId,
        approval: Approval,
        proof: Option<Proof>,
    ) -> Result<InstallAppResponse> {
        let body = InstallAppRequest {
            app_id: app,
            approval,
            proof: keys::checked(proof)?,
        };
        let path = format!("/v1/workspaces/{workspace}/apps");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await
            .map_err(password_error)?;
        decode(resp).await
    }

    /// Approve an installation's waiting upgrade: exactly the version, scopes and actions shown.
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

    /// Stop `installation`'s bot until it's enabled again: its token is refused and it
    /// gets no events.
    pub async fn disable_app(&self, installation: InstallationId) -> Result<InstallationDto> {
        self.installation_action(installation, "disable").await
    }

    /// Let a disabled installation's bot work again.
    pub async fn enable_app(&self, installation: InstallationId) -> Result<InstallationDto> {
        self.installation_action(installation, "enable").await
    }

    /// Remove `installation` from its workspace. Its bot leaves, its token stops working,
    /// and its messages stay, still its.
    pub async fn uninstall_app(&self, installation: InstallationId) -> Result<()> {
        let path = format!("/v1/installations/{installation}");
        Ok(self.shared.api.send(reqwest::Method::DELETE, &path).await?)
    }

    async fn installation_action(
        &self,
        installation: InstallationId,
        action: &str,
    ) -> Result<InstallationDto> {
        let path = format!("/v1/installations/{installation}/{action}");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &serde_json::json!({}))
            .await?;
        decode(resp).await
    }

    /// A new token for an installation's bot; the old one stops working at once.
    /// `proof` as in [`install_app`](Self::install_app).
    pub async fn rotate_bot_token(
        &self,
        installation: InstallationId,
        proof: Option<Proof>,
    ) -> Result<BotTokenResponse> {
        let body = ProofRequest {
            proof: keys::checked(proof)?,
        };
        let path = format!("/v1/installations/{installation}/token");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await
            .map_err(password_error)?;
        decode(resp).await
    }
}

/// `s` as one path segment: anything but letters, digits, `.`, `-` and `_` escaped, so
/// it can't reach another route.
fn path_segment(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub(crate) async fn decode<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    Ok(resp
        .json()
        .await
        .map_err(|e| ApiError::Transport(e.to_string()))?)
}
