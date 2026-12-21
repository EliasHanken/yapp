//! Personal AI tokens and a workspace's AI tools switch (`mcp.v1`, ADR-0020,
//! docs/plans/2026-12-20-connect.md part 3).
//!
//! You make a token for one workspace whose owner or admins turned AI tools on, with your
//! password (and two-step code): the server says it once ([`NewAiToken`]), with the
//! address your AI tool reads from. Nothing here logs or keeps it: every type holding it
//! has a redacted `Debug`, and the app holds it only while its box is on screen. A
//! workspace's owner and admins turn AI tools on and off, see members' tokens (never a
//! token itself, never what anyone asked) and revoke them.
//!
//! Making a token and turning a workspace's AI tools on are refused here, sending
//! nothing, unless the server lists `mcp.v1`. Listing, revoking and turning AI tools off
//! go through as the server allows them (it keeps those routes without `--mcp`): what
//! only narrows never waits.

use std::sync::atomic::Ordering;

use yapp_domain::{AccessTokenId, WorkspaceId};
use yapp_protocol::ai_tokens::{
    AiTokenCreatedResponse, AiTokenDto, AiTokensResponse, AiToolsResponse, CreateAiTokenRequest,
    SetAiToolsRequest,
};
use yapp_protocol::http::ErrorCode;

use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// What a server whose operator hasn't switched AI tools on says, when it answers `503`.
pub const SWITCHED_OFF: &str = "AI tools are switched off on this server.";

/// A token just made: the token itself, this once, and where an AI tool sends it. The
/// app copies it, never draws it, and drops it as soon as its box closes. `Debug` shows
/// no secret.
#[derive(Clone, PartialEq, Eq)]
pub struct NewAiToken {
    /// The token as the lists show it (never the secret).
    pub token: AiTokenDto,
    /// `yapp_mcp_…`.
    secret: String,
    /// The MCP endpoint, on the server's public origin when it gave one.
    endpoint: String,
}

impl std::fmt::Debug for NewAiToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewAiToken")
            .field("token", &self.token)
            .field("secret", &"<redacted>")
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

impl NewAiToken {
    /// `secret` for `token`, read at `origin`'s `/v1/mcp`.
    pub fn new(token: AiTokenDto, secret: String, origin: &str) -> NewAiToken {
        NewAiToken {
            token,
            secret,
            endpoint: format!("{}/v1/mcp", origin.trim_end_matches('/')),
        }
    }

    /// Where an AI tool posts: no secret, safe to show.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The token itself. For the clipboard only.
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// The server's origin, as the stdio bridge takes it (`YAPP_SERVER`).
    fn origin(&self) -> &str {
        self.endpoint.trim_end_matches("/v1/mcp")
    }

    /// A config block for an AI tool that speaks MCP over HTTP with a fixed header: the
    /// endpoint and `Authorization: Bearer`, under `name` ([`config_name`]). Holds the
    /// token: for the clipboard only.
    pub fn http_config(&self, name: &str) -> String {
        let config = serde_json::json!({
            "mcpServers": {
                name: {
                    "type": "http",
                    "url": self.endpoint,
                    "headers": { "Authorization": format!("Bearer {}", self.secret) },
                }
            }
        });
        pretty(&config)
    }

    /// A config block for an AI tool that only starts local servers over stdio: it runs
    /// `yapp-cli mcp`, which relays to the endpoint with the token from `YAPP_MCP_TOKEN`
    /// (docs/plans/2026-12-20-connect.md, slice 9). Holds the token: for the clipboard
    /// only.
    pub fn stdio_config(&self, name: &str) -> String {
        let config = serde_json::json!({
            "mcpServers": {
                name: {
                    "command": "yapp-cli",
                    "args": ["mcp"],
                    "env": {
                        "YAPP_SERVER": self.origin(),
                        "YAPP_MCP_TOKEN": self.secret,
                    },
                }
            }
        });
        pretty(&config)
    }
}

fn pretty(config: &serde_json::Value) -> String {
    // A `Value` of strings and maps always encodes.
    serde_json::to_string_pretty(config).unwrap_or_default()
}

/// What an AI tool's config calls this server: `yapp-` and the workspace's name in
/// lowercase letters, digits and dashes (`yapp-friends`), so two workspaces' tokens can
/// sit side by side; `yapp` alone if nothing of the name is left.
pub fn config_name(workspace_name: &str) -> String {
    let mut slug = String::new();
    for c in workspace_name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    match slug.is_empty() {
        true => "yapp".to_owned(),
        false => format!("yapp-{}", slug.chars().take(32).collect::<String>()),
    }
}

/// A wrong password says so, the operator's switch being off says that; the rest as
/// usual.
fn refusal(e: ApiError) -> ClientError {
    match e {
        ApiError::Status {
            code: ErrorCode::WrongPassword,
            ..
        } => ClientError::WrongPassword,
        ApiError::Status {
            code: ErrorCode::Unavailable,
            ..
        } => ClientError::Refused(SWITCHED_OFF.into()),
        other => other.into(),
    }
}

impl ClientHandle {
    /// Whether the server has personal AI tokens and AI tools (`mcp.v1`: its operator
    /// started it with `--mcp`), as of the last connection: offer them only then; false
    /// until connected once.
    pub fn server_has_ai_tools(&self) -> bool {
        self.shared.server_mcp.load(Ordering::Relaxed)
    }

    /// Asked of a server without them, nothing is sent.
    fn need_ai_tools(&self) -> Result<()> {
        match self.server_has_ai_tools() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// Your live tokens, newest first, and the workspaces where you may make one.
    pub async fn ai_tokens(&self) -> Result<AiTokensResponse> {
        Ok(self.shared.api.get_json("/v1/account/ai-tokens").await?)
    }

    /// Make a token as `req` asks, with your password and, when two-step sign-in is on,
    /// your code as typed (spaces are fine). The name is trimmed. Shown this once.
    pub async fn create_ai_token(&self, mut req: CreateAiTokenRequest) -> Result<NewAiToken> {
        self.need_ai_tools()?;
        req.name = req.name.trim().to_owned();
        req.code = match req.code.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(typed) => Some(crate::two_factor::checked_code(typed)?),
        };
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, "/v1/account/ai-tokens", &req)
            .await
            .map_err(refusal)?;
        let made: AiTokenCreatedResponse = resp
            .json()
            .await
            .map_err(|e| ApiError::Transport(e.to_string()))?;
        Ok(NewAiToken::new(
            made.token,
            made.secret,
            &self.link_origin(),
        ))
    }

    /// Revoke your token `id`: the next call with it is refused.
    pub async fn revoke_ai_token(&self, id: AccessTokenId) -> Result<()> {
        let path = format!("/v1/account/ai-tokens/{id}");
        Ok(self.shared.api.send(reqwest::Method::DELETE, &path).await?)
    }

    /// Revoke every token of yours, in every workspace.
    pub async fn revoke_all_ai_tokens(&self) -> Result<()> {
        Ok(self
            .shared
            .api
            .send(reqwest::Method::DELETE, "/v1/account/ai-tokens")
            .await?)
    }

    /// `workspace`'s switch and its members' live tokens (owners and admins).
    pub async fn workspace_ai_tools(&self, workspace: WorkspaceId) -> Result<AiToolsResponse> {
        let path = format!("/v1/workspaces/{workspace}/ai-tools");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Turn `workspace`'s AI tools on or off (owners and admins). Off revokes every
    /// member's token for it, for good. Answers the page as it is now.
    pub async fn set_workspace_ai_tools(
        &self,
        workspace: WorkspaceId,
        enabled: bool,
    ) -> Result<AiToolsResponse> {
        if enabled {
            self.need_ai_tools()?;
        }
        let path = format!("/v1/workspaces/{workspace}/ai-tools");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::PUT, &path, &SetAiToolsRequest { enabled })
            .await
            .map_err(refusal)?;
        Ok(resp
            .json()
            .await
            .map_err(|e| ApiError::Transport(e.to_string()))?)
    }

    /// Revoke a member's token `id` in `workspace` (owners and admins).
    pub async fn revoke_member_ai_token(
        &self,
        workspace: WorkspaceId,
        id: AccessTokenId,
    ) -> Result<()> {
        let path = format!("/v1/workspaces/{workspace}/ai-tools/tokens/{id}");
        Ok(self.shared.api.send(reqwest::Method::DELETE, &path).await?)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    /// A stand-in shaped like a token, never a real one.
    const SECRET: &str = "yapp_mcp_test-not-a-real-token";

    fn made() -> NewAiToken {
        let token = AiTokenDto {
            id: AccessTokenId::new(),
            workspace_id: WorkspaceId::new(),
            name: "Claude on my laptop".into(),
            scopes: vec![yapp_protocol::ai_tokens::AiScope::ChannelsRead],
            private_channels: false,
            created_at: datetime!(2026-12-21 09:00:00 UTC),
            expires_at: datetime!(2027-01-20 09:00:00 UTC),
            last_used_at: None,
        };
        NewAiToken::new(token, SECRET.into(), "https://chat.example/")
    }

    #[test]
    fn debug_never_shows_the_token() {
        let new = made();
        let shown = format!("{new:?}");
        assert!(!shown.contains(SECRET), "redacted");
        assert!(shown.contains("Claude on my laptop"));
        assert!(shown.contains("https://chat.example/v1/mcp"));
        assert_eq!(new.secret(), SECRET);
    }

    #[test]
    fn the_http_config_names_the_endpoint_and_the_bearer_header() {
        let new = made();
        let config: serde_json::Value =
            serde_json::from_str(&new.http_config("yapp-friends")).unwrap();
        let server = &config["mcpServers"]["yapp-friends"];
        assert_eq!(server["type"], "http");
        assert_eq!(server["url"], "https://chat.example/v1/mcp");
        assert!(server["headers"]["Authorization"] == format!("Bearer {SECRET}"));
    }

    #[test]
    fn the_stdio_config_runs_the_bridge_with_the_token_in_its_environment() {
        let new = made();
        let config: serde_json::Value =
            serde_json::from_str(&new.stdio_config("yapp-friends")).unwrap();
        let server = &config["mcpServers"]["yapp-friends"];
        assert_eq!(server["command"], "yapp-cli");
        assert_eq!(server["args"], serde_json::json!(["mcp"]));
        assert_eq!(server["env"]["YAPP_SERVER"], "https://chat.example");
        assert!(server["env"]["YAPP_MCP_TOKEN"] == SECRET);
    }

    #[test]
    fn a_config_name_is_a_short_slug_of_the_workspace() {
        assert_eq!(config_name("Friends"), "yapp-friends");
        assert_eq!(
            config_name("  Open Source · Team! "),
            "yapp-open-source-team"
        );
        assert_eq!(config_name("日本"), "yapp");
        assert_eq!(config_name(&"a".repeat(80)).len(), "yapp-".len() + 32);
    }
}
