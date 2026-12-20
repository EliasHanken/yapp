//! Personal AI tokens and a workspace's AI tools switch (`mcp.v1`, ADR-0020,
//! docs/plans/2026-12-20-connect.md part 3).
//!
//! A personal AI token lets one person's own AI tool read, through `POST /v1/mcp`,
//! what that person can read in one workspace whose owner or admins turned AI tools on.
//! It works on `/v1/mcp` and nowhere else. It is `yapp_mcp_` and 256 random bits, said
//! once when it's made and never again; the server keeps only its SHA-256.
//!
//! Your own tokens (a session):
//! - `GET /v1/account/ai-tokens` lists your live tokens and the workspaces where you may
//!   make one ([`AiTokensResponse`]);
//! - `POST /v1/account/ai-tokens` ([`CreateAiTokenRequest`], with your password and, if
//!   it's on, your two-step code) makes one: `201` with [`AiTokenCreatedResponse`];
//! - `DELETE /v1/account/ai-tokens/{id}` revokes one, and `DELETE /v1/account/ai-tokens`
//!   revokes all of yours (`204`).
//!
//! A workspace's owner and admins:
//! - `GET /v1/workspaces/{id}/ai-tools` ([`AiToolsResponse`]): the switch and members'
//!   live tokens, never what anyone asked;
//! - `PUT /v1/workspaces/{id}/ai-tools` ([`SetAiToolsRequest`]): turning it off revokes
//!   every token for the workspace;
//! - `DELETE /v1/workspaces/{id}/ai-tools/tokens/{token}` revokes a member's token.
//!
//! Recent use, the token's owner alone (a session):
//! - `GET /v1/account/ai-tokens/{id}/activity` ([`AiTokenActivityResponse`]): every call
//!   an AI tool made with one of your tokens in the last 7 days, revoked ones too.
//!
//! On a server started without `--mcp`, `mcp.v1` isn't listed: making a token or turning
//! the switch on answer `503`; listing and revoking still work.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AccessTokenId, ChannelId, WorkspaceId};

use crate::http::{Redacted, UserDto};

/// The start of every personal AI token, so people and secret scanners can tell it from
/// a session's (`yapp_s_`) or a bot's (`yapp_b_`).
pub const TOKEN_PREFIX: &str = "yapp_mcp_";
/// Live tokens one person may hold for one workspace.
pub const MAX_TOKENS_PER_WORKSPACE: usize = 5;
/// Longest token name, in characters (the display-name rule otherwise).
pub const MAX_NAME_CHARS: usize = 40;
/// How long a token may last, in days; there is no token that never ends.
pub const EXPIRY_DAYS: [u16; 3] = [7, 30, 90];
/// What a token lasts when the request doesn't say.
pub const DEFAULT_EXPIRY_DAYS: u16 = 30;

/// What a token may read. There is no scope that writes: a request naming any other
/// scope fails to decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AiScope {
    /// Who you are, the workspace, and its channels in reach. Every token has it.
    #[serde(rename = "channels:read")]
    ChannelsRead,
    /// Searching and reading messages in channels in reach.
    #[serde(rename = "messages:read")]
    MessagesRead,
    /// The workspace's member list.
    #[serde(rename = "members:read")]
    MembersRead,
    /// Named by a newer server.
    #[serde(other)]
    Unknown,
}

impl AiScope {
    /// Every scope this build knows, in order.
    pub const ALL: [AiScope; 3] = [
        AiScope::ChannelsRead,
        AiScope::MessagesRead,
        AiScope::MembersRead,
    ];

    /// The name stored and sent.
    pub fn as_str(self) -> &'static str {
        match self {
            AiScope::ChannelsRead => "channels:read",
            AiScope::MessagesRead => "messages:read",
            AiScope::MembersRead => "members:read",
            AiScope::Unknown => "unknown",
        }
    }

    /// The scope stored as `name`; `Unknown` for anything else.
    pub fn from_stored(name: &str) -> AiScope {
        AiScope::ALL
            .into_iter()
            .find(|s| s.as_str() == name)
            .unwrap_or(AiScope::Unknown)
    }
}

impl yapp_domain::Known for AiScope {
    fn is_known(&self) -> bool {
        !matches!(self, AiScope::Unknown)
    }
}

/// One personal AI token, as its owner and the workspace's managers see it. Never the
/// token itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTokenDto {
    pub id: AccessTokenId,
    /// The one workspace it reads.
    pub workspace_id: WorkspaceId,
    /// What its owner called it ("Claude on my laptop"); workspace managers see it too.
    pub name: String,
    /// Always holds `channels:read`.
    pub scopes: Vec<AiScope>,
    /// Whether it reads the private channels its owner is in, besides public ones.
    pub private_channels: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// When an AI tool last used it; `None` if never.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_used_at: Option<OffsetDateTime>,
}

/// `GET /v1/account/ai-tokens`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTokensResponse {
    /// Your live tokens (not revoked, not expired), newest first.
    pub tokens: Vec<AiTokenDto>,
    /// Workspaces you're in whose AI tools are on: where you may make a token.
    pub workspaces: Vec<WorkspaceId>,
}

/// Body of `POST /v1/account/ai-tokens`. No `Debug` of the password or code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateAiTokenRequest {
    /// A workspace you're in, whose AI tools are on.
    pub workspace_id: WorkspaceId,
    /// One line, 1 to [`MAX_NAME_CHARS`] characters, nothing hidden.
    pub name: String,
    /// What it may read besides `channels:read`, which every token has. A scope this
    /// server doesn't know fails the request.
    #[serde(default, deserialize_with = "crate::strict::known_all")]
    pub scopes: Vec<AiScope>,
    /// Read the private channels you're in too. Off unless ticked: the others in a
    /// private channel didn't choose to have it read by your AI tool.
    #[serde(default)]
    pub private_channels: bool,
    /// One of [`EXPIRY_DAYS`]; [`DEFAULT_EXPIRY_DAYS`] when left out.
    #[serde(default = "default_expiry")]
    pub expires_in_days: u16,
    /// Your password: a stolen session alone can't make a token that outlives it.
    pub password: String,
    /// Your two-step code, when two-step sign-in is on. Used up as at sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

fn default_expiry() -> u16 {
    DEFAULT_EXPIRY_DAYS
}

impl std::fmt::Debug for CreateAiTokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateAiTokenRequest")
            .field("workspace_id", &self.workspace_id)
            .field("name", &self.name)
            .field("scopes", &self.scopes)
            .field("private_channels", &self.private_channels)
            .field("expires_in_days", &self.expires_in_days)
            .field("password", &Redacted)
            .field("code", &self.code.as_ref().map(|_| Redacted))
            .finish()
    }
}

/// A token just made: it, and the token itself this once. `Debug` doesn't show the
/// token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTokenCreatedResponse {
    pub token: AiTokenDto,
    /// `yapp_mcp_…`: what the AI tool sends as `Authorization: Bearer`. Never said again.
    pub secret: String,
}

impl std::fmt::Debug for AiTokenCreatedResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiTokenCreatedResponse")
            .field("token", &self.token)
            .field("secret", &Redacted)
            .finish()
    }
}

/// A member's live token, for the workspace's managers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberAiTokenDto {
    /// Whose it is.
    pub user: UserDto,
    pub token: AiTokenDto,
}

/// `GET /v1/workspaces/{id}/ai-tools`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiToolsResponse {
    /// Whether members may let their AI tools read this workspace.
    pub enabled: bool,
    /// Members' live tokens, newest first.
    pub tokens: Vec<MemberAiTokenDto>,
}

/// Body of `PUT /v1/workspaces/{id}/ai-tools`; answered with [`AiToolsResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetAiToolsRequest {
    pub enabled: bool,
}

/// One of the read-only tools `/v1/mcp` offers (Connect slice 7). The name is the MCP
/// tool's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiTool {
    /// Who the token acts for, its workspace, scopes and what's left of today's limits.
    About,
    ListChannels,
    SearchMessages,
    ReadChannel,
    ReadThread,
    ListMembers,
    /// Named by a newer server.
    #[serde(other)]
    Unknown,
}

impl AiTool {
    /// Every tool this build knows, in the order `tools/list` gives them.
    pub const ALL: [AiTool; 6] = [
        AiTool::About,
        AiTool::ListChannels,
        AiTool::SearchMessages,
        AiTool::ReadChannel,
        AiTool::ReadThread,
        AiTool::ListMembers,
    ];

    /// The MCP tool's name, also what's stored.
    pub fn as_str(self) -> &'static str {
        match self {
            AiTool::About => "about",
            AiTool::ListChannels => "list_channels",
            AiTool::SearchMessages => "search_messages",
            AiTool::ReadChannel => "read_channel",
            AiTool::ReadThread => "read_thread",
            AiTool::ListMembers => "list_members",
            AiTool::Unknown => "unknown",
        }
    }

    /// The tool named `name`, if this build knows it.
    pub fn named(name: &str) -> Option<AiTool> {
        AiTool::ALL.into_iter().find(|t| t.as_str() == name)
    }

    /// The scope a token needs for it.
    pub fn scope(self) -> AiScope {
        match self {
            AiTool::About | AiTool::ListChannels | AiTool::Unknown => AiScope::ChannelsRead,
            AiTool::SearchMessages | AiTool::ReadChannel | AiTool::ReadThread => {
                AiScope::MessagesRead
            }
            AiTool::ListMembers => AiScope::MembersRead,
        }
    }

    /// Whether what it returns is messages, counted against the daily message cap.
    pub fn returns_messages(self) -> bool {
        self.scope() == AiScope::MessagesRead
    }
}

/// One call an AI tool made with your token: a row of Recent use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTokenCallDto {
    pub tool: AiTool,
    /// The channel it read, when it named one the token reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    /// Messages, channels or members it returned.
    pub result_count: u32,
    /// The words it searched for, as the search used them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    /// False when it was refused or failed (a channel out of reach, a bad argument).
    pub ok: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
}

/// `GET /v1/account/ai-tokens/{id}/activity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTokenActivityResponse {
    /// The last 7 days' calls, newest first.
    pub calls: Vec<AiTokenCallDto>,
}
