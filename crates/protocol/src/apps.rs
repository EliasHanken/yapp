//! Apps and their installations (M3, ADR-0016): registering an app from its manifest,
//! installing it into a workspace with an admin's approval, and managing it there.
//!
//! Scopes travel as their names (`messages:read`), so an app built against a newer
//! server's scopes still reads here.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AppId, GameId, GameLabel, InstallationId, UserId, WorkspaceId};

use crate::http::{Redacted, UserDto};
use crate::keys::Proof;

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
    /// Who made it, for the admin deciding whether to install it. Every route returning
    /// an app names it; `None` only from a server older than Connect slice 1.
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
/// for the bot gateway. The answer is the address as stored ([`WebhookDto`]). Only the developer
/// sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetWebhookRequest {
    pub url: Option<String>,
    /// For an address, on a server with [`KEYS`](crate::version::KEYS). None is needed to clear it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

/// Where an app gets its events, answered to [`SetWebhookRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookDto {
    pub url: Option<String>,
}

/// What an admin approves: the exact version, scopes and actions they were shown. The server
/// refuses (`manifest_changed`) if the app's latest version differs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub version: String,
    pub scopes: Vec<String>,
    /// All that the version asks people a yes for, each by its id and title. The server refuses
    /// (`conflict`) an approval that leaves them out: an older app's, which can't show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<AppActionDto>,
}

/// `POST /v1/workspaces/{id}/apps` (owner and admins): install an app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallAppRequest {
    pub app_id: AppId,
    #[serde(flatten)]
    pub approval: Approval,
    /// Asked for unless it's one of YAPP's own ([`crate::keys`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

/// A version waiting for an admin, because it asks for scopes not yet approved, or adds or
/// renames something that it asks people a yes for. The installation keeps running on the version
/// it has until then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpgradeDto {
    pub version: String,
    pub scopes: Vec<String>,
    /// All that this version asks people a yes for (`asks.v1`), new or not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<AppActionDto>,
    /// This server can't read all of it, as a newer one stored it: it can't be approved until the
    /// server is updated.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_newer_server: bool,
}

/// Something an app may ask people a yes for: one of its manifest's `[[actions]]`.
///
/// An approval names all of it. Another field has to be compared by the server's `check_approval`
/// too, and an app from before it, which can't show it, mustn't get past that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppActionDto {
    pub id: String,
    pub title: String,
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
    /// It comes with YAPP and runs on this server ([`crate::official`]): there's no token
    /// to make for its bot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub official: bool,
    /// The server made it for this person ([`crate::making`]): they link its computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<UserId>,
    /// Its bot has no token: that was ended, or no computer is linked to an app the server made.
    /// It hears and says nothing until it has a new one. Never for an official app's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_token: bool,
    /// While it [needs a token](Self::needs_token): the host of the app's own address, which hears
    /// again once there's a new one. Whoever makes that looks at it first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sends_to: Option<String>,
    /// The games that name an app the server made as their program, whether or not it may be that
    /// yet: only then is there something to allow (`POST /v1/installations/{id}/games`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<AppGameDto>,
}

/// A game that names an app as its program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppGameDto {
    pub id: GameId,
    pub name: GameLabel,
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

/// `POST /v1/workspaces/{id}/apps`: the installation, and its bot's token, shown this
/// once. An official app's bot runs beside the server and nobody gets its token: it's
/// empty.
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
    /// Which app it is: what a game with a program names ([`crate::games::GameDto::program`]).
    /// `None` from an older server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<AppId>,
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
    /// It comes with YAPP and runs on this server ([`crate::official`]). Only the
    /// server's own program can say so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub official: bool,
    /// The server made it for whoever asks ([`crate::making`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub made_by_you: bool,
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
    /// The bots of YAPP's own apps here, newest first: those switched off or removed too,
    /// whose messages stay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub official_bots: Vec<UserId>,
}

/// `POST /v1/installations/{id}/token` with a [`ProofRequest`](crate::keys::ProofRequest): a new
/// token for the bot; the old one stops working. Shown this once.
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
    /// What this server can do that a bot may have to ask about first, such as
    /// `message_cards.v1` ([`crate::version`]). Empty from servers before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Whose agent it is ([`crate::agents`]), if it's one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<UserDto>,
}

/// `POST /v1/apps/{id}/webhook-secret` (its developer, `apps.dev.v1`): a new webhook
/// secret, shown this once. The one before keeps signing beside it, newest first, until
/// `previous_until` (a day), or until `DELETE /v1/apps/{id}/webhook-secret/previous`
/// ends the overlap.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookSecretResponse {
    pub webhook_secret: String,
    #[serde(with = "time::serde::rfc3339")]
    pub previous_until: OffsetDateTime,
}

impl std::fmt::Debug for WebhookSecretResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookSecretResponse")
            .field("webhook_secret", &Redacted)
            .field("previous_until", &self.previous_until)
            .finish()
    }
}

/// Where an app is installed, as its developer sees it
/// (`GET /v1/apps/{id}/installations`, `apps.dev.v1`): how it's doing there, never who
/// is in it. A workspace's name only when the developer is a member of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeveloperInstallationDto {
    pub id: InstallationId,
    pub workspace_id: WorkspaceId,
    /// The workspace's name, if the developer is a member; otherwise "Another workspace".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    /// The version it runs.
    pub version: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub killed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// A newer version waits for that workspace's admins to approve it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_version: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub installed_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivery: Option<DeliveryDto>,
}

/// `GET /v1/apps/{id}/installations`, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeveloperInstallationsResponse {
    pub installations: Vec<DeveloperInstallationDto>,
}

/// What a log row is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLogKind {
    /// An attempt at sending the bot an event, or what became of one.
    Delivery,
    /// The bot API refused the bot a request.
    Api,
    /// A kind a newer server knows.
    #[serde(other)]
    Unknown,
}

/// How it went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLogOutcome {
    /// The bot got the event.
    Delivered,
    /// An attempt failed; it's tried again later.
    Failed,
    /// It went unsent: the installation may no longer receive it.
    Dropped,
    /// It stopped being tried: a day of failures, too large, or a full queue.
    DeadLetter,
    /// The bot API refused a request.
    Refused,
    /// An outcome a newer server knows.
    #[serde(other)]
    Unknown,
}

/// One row of an app's log (`apps.dev.v1`): metadata only. Never a body, a message, a
/// header, a URL, a channel or message id, or a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLogEntryDto {
    /// Rows are paged by it: pass the last one's as `before`.
    pub id: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub kind: AppLogKind,
    pub installation_id: InstallationId,
    pub workspace_id: WorkspaceId,
    /// The workspace's name, if the developer is a member of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    /// For a delivery, the event's type (`message.created`); for the API, the method
    /// and route (`POST /v1/bot/channels/{id}/messages`), never the ids in it.
    pub what: String,
    pub outcome: AppLogOutcome,
    /// The HTTP status the webhook answered, or the API answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Why, in a word: for a delivery `timeout`, `unreachable`, `tls`, `blocked`,
    /// `http_4xx`, `http_5xx`, `not_acked`, `not_allowed`, `expired`, …; for the API its
    /// error code (`missing_scope`, `rate_limited`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A little more, where it helps: the scope that was missing, the limit that was hit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// How long the attempt took, for a delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
    /// Which try at the event it was, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
}

/// `GET /v1/apps/{id}/log?before=&errors=` (its developer): newest first, 50 a page.
/// `next_before` is set when there's more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLogResponse {
    pub entries: Vec<AppLogEntryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before: Option<i64>,
}
