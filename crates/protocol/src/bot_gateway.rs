//! The bot gateway (M3 slice 4b, ADR-0016 section 6): a WebSocket at `/v1/bot/gateway`
//! carrying events to apps without a webhook address. The bot's first frame is `hello`
//! with its token; the server answers `ready`, then sends each event as `event` and
//! waits for the bot's `ack` before sending the next in the same lane. Events not acked
//! are sent again, the same `delivery_id`, after a reconnect.

use serde::{Deserialize, Serialize};
use yapp_domain::{AppId, DeliveryId, InstallationId, WorkspaceId};

use crate::events::EventEnvelope;
use crate::gateway::DecodeError;

/// The most a bot may send in one frame: a `hello` or an `ack` is far smaller.
pub const MAX_BOT_FRAME_BYTES: usize = 4096;

/// How the server closes a bot's connection.
pub mod close {
    /// The token is unknown.
    pub const AUTH_FAILED: u16 = 4000;
    /// Not a frame a bot may send.
    pub const BAD_FRAME: u16 = 4002;
    /// The token stopped working: the installation was disabled, removed or its token
    /// rotated, or the app was switched off. Don't reconnect with this token.
    pub const REVOKED: u16 = 4004;
    /// No `hello` in time.
    pub const HELLO_TIMEOUT: u16 = 4005;
    /// Another connection with this installation's token took over.
    pub const REPLACED: u16 = 4010;
    /// The server is going away; reconnect.
    pub const SERVER_RESTART: u16 = 1012;
}

/// What a bot sends.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BotClientFrame {
    /// The first frame: the bot's token.
    Hello { token: String },
    /// Event `delivery_id` was received.
    Ack { delivery_id: DeliveryId },
}

impl BotClientFrame {
    /// Decode a bot's frame; anything else is an error (the server closes with
    /// [`close::BAD_FRAME`]).
    pub fn decode(text: &str) -> Result<BotClientFrame, DecodeError> {
        Ok(serde_json::from_str(text)?)
    }
}

/// Never prints the token.
impl std::fmt::Debug for BotClientFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BotClientFrame::Hello { .. } => f.write_str("Hello { token: <redacted> }"),
            BotClientFrame::Ack { delivery_id } => f
                .debug_struct("Ack")
                .field("delivery_id", delivery_id)
                .finish(),
        }
    }
}

/// What the server sends a bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotServerFrame {
    /// The token was accepted: whose connection this is.
    Ready {
        installation_id: InstallationId,
        app_id: AppId,
        workspace_id: WorkspaceId,
    },
    /// An event; answer with an `ack` naming its `delivery_id`.
    Event { event: Box<EventEnvelope> },
}
