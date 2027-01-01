//! The bot gateway (M3 slice 4b, ADR-0016 section 6): a WebSocket at `/v1/bot/gateway`
//! carrying events to apps without a webhook address. The bot gives its token in the
//! opening request's `Authorization: Bearer` header, never in a frame (M3 slice 9): an
//! unknown or missing token is refused with `401` before any WebSocket exists, one that
//! stopped working with `403` (`app_disabled`). The server's first frame is `ready`;
//! then it sends each event as `event` and waits for the bot's `ack` before sending the
//! next in the same lane. Events not acked are sent again, the same `delivery_id`, after
//! a reconnect.
//!
//! `panel.watching`, `voice.room` and `voice.ended` are no events: they say how things are now,
//! aren't acked, and are never kept for later.

use serde::{Deserialize, Serialize};
use yapp_domain::{AppId, ChannelId, DeliveryId, InstallationId, WorkspaceId};

use crate::bot_voice::PlaceEnded;
use crate::events::EventEnvelope;
use crate::gateway::DecodeError;

/// The most a bot may send in one frame: an `ack` is far smaller.
pub const MAX_BOT_FRAME_BYTES: usize = 4096;

/// How the server closes a bot's connection.
pub mod close {
    /// Not a frame a bot may send.
    pub const BAD_FRAME: u16 = 4002;
    /// The token stopped working: the installation was disabled, removed or its token
    /// rotated, or the app was switched off. Don't reconnect with this token.
    pub const REVOKED: u16 = 4004;
    /// Another connection with this installation's token took over.
    pub const REPLACED: u16 = 4010;
    /// The server is going away; reconnect.
    pub const SERVER_RESTART: u16 = 1012;
}

/// What a bot sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BotClientFrame {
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
    /// Somebody looks at this live sheet of the bot's panel now, or nobody does any more
    /// ([`crate::live_lines`]): never who, or how many. A new connection hears of each sheet
    /// that somebody looks at.
    #[serde(rename = "panel.watching")]
    Watching {
        channel_id: ChannelId,
        panel_id: String,
        sheet: String,
        on: bool,
    },
    /// How it is in a voice room the bot may play in ([`crate::bot_voice`]), at each change. A
    /// new connection hears of each room it's allowed in.
    #[serde(rename = "voice.room")]
    VoiceRoom {
        channel_id: ChannelId,
        /// It may play there; `false` once, when that's over.
        allowed: bool,
        /// Somebody is in the room: never who, or how many.
        anyone: bool,
        /// Somebody listens to the bot there.
        listened: bool,
        /// Everybody in the workspace sees the room
        /// ([`BotVoiceRoomDto::everyone`](crate::bot_voice::BotVoiceRoomDto::everyone)).
        #[serde(default)]
        everyone: bool,
    },
    /// The bot's place in this room ended, and not because it left.
    #[serde(rename = "voice.ended")]
    VoiceEnded {
        channel_id: ChannelId,
        why: PlaceEnded,
    },
    /// A frame a newer server sends: skipped. Never sent.
    #[serde(other)]
    Unknown,
}
