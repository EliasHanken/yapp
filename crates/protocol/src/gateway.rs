//! WebSocket gateway frames: `{"t": "<type>", "d": {...}}` text frames.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, Presence, Seq, Status, UserId};

use crate::http::{MessageDto, UserDto, VoiceStateDto};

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
    /// Sent once after resume: everyone you share something with who is shown as
    /// connected right now. Anyone missing is offline.
    #[serde(rename = "presence.snapshot")]
    PresenceSnapshot { statuses: Vec<PresenceEntry> },
    /// Someone you share something with is now shown with another status.
    #[serde(rename = "presence.updated")]
    PresenceUpdated(PresenceEntry),
    /// You (on any device) chose another status. Sent only to your own connections.
    #[serde(rename = "presence.set")]
    PresenceSet { presence: Presence },
    /// Sent once after `ready` (and the presence snapshot) to `voice.v1` connections:
    /// who is in the voice channels you can read.
    #[serde(rename = "voice.snapshot")]
    VoiceSnapshot { states: Vec<VoiceStateDto> },
    /// Someone joined a voice channel you can read, or changed their mute or deafen
    /// there. It replaces what you held for them.
    #[serde(rename = "voice.joined")]
    VoiceJoined(VoiceStateDto),
    /// Someone left a voice channel you can read (or moved to another).
    #[serde(rename = "voice.left")]
    VoiceLeft {
        user_id: UserId,
        channel_id: ChannelId,
    },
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
    /// The status you chose (missing means online).
    #[serde(default, skip_serializing_if = "is_online")]
    pub presence: Presence,
}

fn is_online(p: &Presence) -> bool {
    *p == Presence::Online
}

/// One person's status, as others see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceEntry {
    pub user_id: UserId,
    pub status: Status,
}

const KNOWN_SERVER_FRAMES: &[&str] = &[
    "ready",
    "message.created",
    "message.updated",
    "channel.revised",
    "read.updated",
    "user.updated",
    "presence.snapshot",
    "presence.updated",
    "presence.set",
    "voice.snapshot",
    "voice.joined",
    "voice.left",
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
