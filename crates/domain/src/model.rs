use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{ChannelId, ClientMessageId, MessageBody, MessageId, UserId};

/// Per-channel, gap-free sequence number (ADR-0004). Never negative.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Seq(i64);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("sequence numbers cannot be negative")]
pub struct SeqError;

impl Seq {
    pub const ZERO: Seq = Seq(0);

    #[must_use]
    pub fn next(self) -> Seq {
        Seq(self.0 + 1)
    }

    pub fn get(self) -> i64 {
        self.0
    }

    pub fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

impl TryFrom<i64> for Seq {
    type Error = SeqError;
    fn try_from(v: i64) -> Result<Self, Self::Error> {
        if v < 0 { Err(SeqError) } else { Ok(Seq(v)) }
    }
}

impl<'de> Deserialize<'de> for Seq {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Seq::try_from(i64::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Public,
    Private,
    /// A kind a newer server knows: the app hides the channel. Never stored or accepted.
    #[serde(other)]
    Unknown,
}

impl ChannelKind {
    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ChannelKind::Public => "public",
            ChannelKind::Private => "private",
            ChannelKind::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<ChannelKind> {
        match s {
            "public" => Some(ChannelKind::Public),
            "private" => Some(ChannelKind::Private),
            _ => None,
        }
    }
}

/// What a channel carries besides its text chat (M2a): a voice channel also has a voice
/// room. Text is the default and is left out on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelMedium {
    #[default]
    Text,
    Voice,
    /// Posts instead of a running chat (docs/plans/2026-12-17-forum.md): each post is a
    /// thread root with a title. Apps without `forum.v1` read it as `Unknown` and hide
    /// the channel.
    Forum,
    /// A medium a newer server knows: the app hides the channel. Never stored or
    /// accepted.
    #[serde(other)]
    Unknown,
}

impl ChannelMedium {
    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ChannelMedium::Text => "text",
            ChannelMedium::Voice => "voice",
            ChannelMedium::Forum => "forum",
            ChannelMedium::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<ChannelMedium> {
        match s {
            "text" => Some(ChannelMedium::Text),
            "voice" => Some(ChannelMedium::Voice),
            "forum" => Some(ChannelMedium::Forum),
            _ => None,
        }
    }

    pub fn is_text(&self) -> bool {
        *self == ChannelMedium::Text
    }
}

/// Most people in one voice channel at once (M2a alpha).
pub const MAX_VOICE_PARTICIPANTS: usize = 25;

/// Most people in one direct-message conversation, including its creator.
pub const MAX_DIRECT_MEMBERS: usize = 10;

/// Files one message may carry.
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Created the workspace; sets roles. Exactly one per workspace.
    Owner,
    /// Manages channels.
    Admin,
    /// Keeps the peace among members (beta slice 5a): see [`crate::Power`].
    Moderator,
    Member,
    /// A role a newer server knows: shown as a member, and given no power by this build.
    /// Never stored or accepted.
    #[serde(other)]
    Unknown,
}

impl Role {
    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Moderator => "moderator",
            Role::Member => "member",
            Role::Unknown => "unknown",
        }
    }

    /// How this build shows the role: one it doesn't know reads as a member.
    pub fn shown(self) -> Role {
        match self {
            Role::Unknown => Role::Member,
            known => known,
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "owner" => Some(Role::Owner),
            "admin" => Some(Role::Admin),
            "moderator" => Some(Role::Moderator),
            "member" => Some(Role::Member),
            _ => None,
        }
    }

    /// May create channels and manage who is in private ones.
    pub fn manages_channels(self) -> bool {
        self.may(crate::Power::ManageChannels)
    }
}

/// A persisted message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub channel_id: ChannelId,
    pub seq: Seq,
    pub author_id: UserId,
    pub client_message_id: ClientMessageId,
    pub body: MessageBody,
    pub created_at: OffsetDateTime,
}

crate::known::known_unless_unknown!(ChannelKind, ChannelMedium, Role);

#[cfg(test)]
mod known_tests {
    use super::*;
    use crate::Known;

    #[test]
    fn catch_alls_are_never_read_from_storage() {
        assert_eq!(Role::parse("unknown"), None);
        assert_eq!(ChannelKind::parse("unknown"), None);
        assert_eq!(ChannelMedium::parse("unknown"), None);
        assert!(!Role::Unknown.is_known() && Role::Member.is_known());
        assert!(!ChannelMedium::Unknown.is_known() && ChannelMedium::Voice.is_known());
    }

    #[test]
    fn a_forum_is_a_medium_stored_and_sent_as_forum() {
        assert_eq!(ChannelMedium::parse("forum"), Some(ChannelMedium::Forum));
        assert_eq!(ChannelMedium::Forum.as_str(), "forum");
        assert_eq!(
            serde_json::to_string(&ChannelMedium::Forum).unwrap(),
            "\"forum\""
        );
        assert!(ChannelMedium::Forum.is_known() && !ChannelMedium::Forum.is_text());
    }
}
