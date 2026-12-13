//! WebSocket gateway frames: `{"t": "<type>", "d": {...}}` text frames.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, Seq};

use crate::http::{MessageDto, UserDto};

/// Maximum size of one gateway frame in bytes.
pub const MAX_FRAME_BYTES: usize = 65536;

/// WebSocket close codes used by the gateway.
pub mod close {
    pub const AUTH_FAILED: u16 = 4000;
    pub const UNSUPPORTED_PROTOCOL: u16 = 4001;
    pub const BAD_FRAME: u16 = 4002;
    pub const RESYNC_REQUIRED: u16 = 4003;
    pub const SESSION_REVOKED: u16 = 4004;
    pub const HELLO_TIMEOUT: u16 = 4005;
    /// Standard "service restart".
    pub const SERVER_RESTART: u16 = 1012;
}

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("malformed frame: {0}")]
    Malformed(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d")]
pub enum ClientFrame {
    #[serde(rename = "hello")]
    Hello(Hello),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub token: String,
    pub features: Vec<String>,
    /// Last contiguous sequence number held per cached channel (ADR-0004).
    #[serde(default)]
    pub resume: BTreeMap<ChannelId, Seq>,
    /// The revision each cached channel's edits and deletes are caught up to, from the
    /// last `channel.revised` (ADR-0004 amendment). Missing means 0.
    #[serde(default)]
    pub revisions: BTreeMap<ChannelId, u64>,
}

impl ClientFrame {
    /// Decode a client frame. Unknown frame types are errors (the server closes with
    /// `BAD_FRAME`).
    pub fn decode(text: &str) -> Result<ClientFrame, DecodeError> {
        Ok(serde_json::from_str(text)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d")]
pub enum ServerFrame {
    #[serde(rename = "ready")]
    Ready(Ready),
    #[serde(rename = "message.created")]
    MessageCreated { message: MessageDto },
    /// A message's new state after an edit or delete.
    #[serde(rename = "message.updated")]
    MessageUpdated { message: MessageDto },
    /// Every edit and delete in the channel up to `rev` has been sent: the client may
    /// store `rev` as its revision cursor for the channel.
    #[serde(rename = "channel.revised")]
    ChannelRevised { channel_id: ChannelId, rev: u64 },
    /// You (on any device) have read the channel up to `seq`. Sent only to your own
    /// connections.
    #[serde(rename = "read.updated")]
    ReadUpdated { channel_id: ChannelId, seq: Seq },
    /// Someone you share a workspace or conversation with (or you) changed their name
    /// or picture.
    #[serde(rename = "user.updated")]
    UserUpdated { user: UserDto },
    #[serde(rename = "channel.reset")]
    ChannelReset {
        channel_id: ChannelId,
        latest_seq: Seq,
    },
    #[serde(rename = "channel.unavailable")]
    ChannelUnavailable { channel_id: ChannelId },
    #[serde(rename = "resync_required")]
    ResyncRequired {},
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub protocol: u32,
    pub features: Vec<String>,
    pub user: UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub session_expires_at: OffsetDateTime,
}

const KNOWN_SERVER_FRAMES: &[&str] = &[
    "ready",
    "message.created",
    "message.updated",
    "channel.revised",
    "read.updated",
    "user.updated",
    "channel.reset",
    "channel.unavailable",
    "resync_required",
];

impl ServerFrame {
    /// Decode a server frame. Returns `Ok(None)` for a frame type this build does not
    /// know (forward compatibility); a known type with an invalid payload is an error.
    pub fn decode(text: &str) -> Result<Option<ServerFrame>, DecodeError> {
        #[derive(Deserialize)]
        struct Envelope<'a> {
            #[serde(borrow)]
            t: std::borrow::Cow<'a, str>,
        }
        let env: Envelope<'_> = serde_json::from_str(text)?;
        if !KNOWN_SERVER_FRAMES.contains(&env.t.as_ref()) {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(text)?))
    }
}
