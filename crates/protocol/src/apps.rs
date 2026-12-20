//! Apps and their installations (M3, ADR-0016): registering an app from its manifest,
//! installing it into a workspace with an admin's approval, and managing it there.
//!
//! Scopes travel as their names (`messages:read`), so an app built against a newer
//! server's scopes still reads here.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AppId, InstallationId, WorkspaceId};

use crate::http::{Redacted, UserDto};

/// `POST /v1/apps` (register) and `POST /v1/apps/{id}/versions` (a new version): the
/// app's `yapp-app.toml`, as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestUpload {
    pub manifest: String,
}

/// A registered app, as its developer and the admins deciding to install it see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppDto {
    pub id: AppId,
    /// Its latest version's manifest, as canonical JSON (ADR-0016 section 2).
    pub manifest: serde_json::Value,
    /// An instance admin switched it off everywhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub killed: bool,
    /// Its developer paused it: every installation behaves as disabled until they
    /// resume it (Connect slice 1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// Admins of other workspaces may find and install it. A private app (the default)
    /// is seen and installed only by its developer, into workspaces they own or run,
    /// and by instance admins (Connect slice 1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// Who made it, for the admin deciding whether to install it. Only where the app is
    /// looked at to install it (`GET /v1/apps/{id}` and by manifest id), not in its
    /// developer's own lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer: Option<UserDto>,
}

/// `PATCH /v1/apps/{id}`: its developer pauses or resumes it, or shares it or makes it
/// private again. A field left out stays as it is. Un-sharing stops new installs and
/// leaves existing ones alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAppRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<bool>,
}

/// `POST /v1/apps`: the app, and its webhook secret. The secret is shown this once.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterAppResponse {
    pub app: AppDto,
    pub webhook_secret: String,
}

impl std::fmt::Debug for RegisterAppResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisterAppResponse")
            .field("app", &self.app)
            .field("webhook_secret", &Redacted)
            .finish()
    }
}

/// `GET /v1/apps`: the apps you registered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListAppsResponse {
    pub apps: Vec<AppDto>,
}

/// `PUT /v1/apps/{id}/killed` (instance admins): switch an app off on every workspace, or
/// back on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetKilledRequest {
    pub killed: bool,
}

/// `PUT /v1/apps/{id}/webhook` (the developer): where the app gets its events, or `null`
/// for the bot gateway. The answer is the address as stored. Only the developer sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookDto {
    pub url: Option<String>,
}

/// What an admin approves: the exact version and scopes they were shown. The server
/// refuses (`manifest_changed`) if the app's latest version differs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub version: String,
    pub scopes: Vec<String>,
}

/// `POST /v1/workspaces/{id}/apps` (owner and admins): install an app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallAppRequest {
    pub app_id: AppId,
    #[serde(flatten)]
    pub approval: Approval,
}

/// A version waiting for an admin, because it asks for scopes not yet approved. The
/// installation keeps running on the version it has until then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpgradeDto {
    pub version: String,
    pub scopes: Vec<String>,
}

/// An app installed in a workspace, as its owner and admins see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallationDto {
    pub id: InstallationId,
    pub app_id: AppId,
    pub workspace_id: WorkspaceId,
    /// The app's user in the workspace.
    pub bot: UserDto,
    /// The approved version's manifest, as canonical JSON: what the bot runs on.
    pub manifest: serde_json::Value,
    pub version: String,
    pub scopes: Vec<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub killed: bool,
    /// Its developer paused the app: the bot behaves as disabled until they resume it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_upgrade: Option<PendingUpgradeDto>,
    #[serde(with = "time::serde::rfc3339")]
    pub installed_at: OffsetDateTime,
    /// How the last try at sending its bot an event went; none before the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivery: Option<DeliveryDto>,
    /// Its version was stored by a newer server (read after a rollback), which this one
    /// can't read in full: it offers less or nothing here, and can't be approved again
    /// until the server is updated. It can still be switched off and removed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_newer_server: bool,
}

/// One try at sending a bot an event, by webhook or over its gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryDto {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// Why it failed, in a few words (`webhook answered 500`, `not acked`); none when
    /// the bot got it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `POST /v1/workspaces/{id}/apps`: the installation, and its bot's token, shown this once.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallAppResponse {
    pub installation: InstallationDto,
    pub token: String,
}

impl std::fmt::Debug for InstallAppResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallAppResponse")
            .field("installation", &self.installation)
            .field("token", &Redacted)
            .finish()
    }
}

/// `GET /v1/workspaces/{id}/apps` (owner and admins).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListInstallationsResponse {
    pub installations: Vec<InstallationDto>,
}

/// An app working in a workspace, as every member sees it
/// (`GET /v1/workspaces/{id}/apps/summary`): enough to know what it is and what it may
/// see and do, never how it's run. There's no manifest, webhook, token, secret, pending
/// upgrade or switch-off detail here; disabled and switched-off apps aren't listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceAppDto {
    /// The app's user in the workspace.
    pub bot: UserDto,
    /// The approved version's name and description.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Who installed it, while their account exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<UserDto>,
    #[serde(with = "time::serde::rfc3339")]
    pub added_at: OffsetDateTime,
    /// Its slash commands, when it was approved for `commands`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<AppCommandDto>,
    /// What it was approved to do, as scope names (`messages:read`).
    pub scopes: Vec<String>,
}

/// One of an app's slash commands, in [`WorkspaceAppDto`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCommandDto {
    /// What follows the `/`.
    pub name: String,
    pub description: String,
    /// What it takes (M3 slice 11).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<crate::interactions::CommandOptionDto>,
}

/// `GET /v1/workspaces/{id}/apps/summary` (any member).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceAppsResponse {
    pub apps: Vec<WorkspaceAppDto>,
}

/// `POST /v1/installations/{id}/token`: a new token for the bot; the old one stops
/// working. Shown this once.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotTokenResponse {
    pub token: String,
}

impl std::fmt::Debug for BotTokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BotTokenResponse")
            .field("token", &Redacted)
            .finish()
    }
}

/// `GET /v1/bot/me`, with a bot token: who the bot is and what it may do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSelfDto {
    pub user: UserDto,
    pub installation_id: InstallationId,
    pub app_id: AppId,
    pub workspace_id: WorkspaceId,
    pub version: String,
    pub scopes: Vec<String>,
}
