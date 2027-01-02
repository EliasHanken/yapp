//! The bot API (M3, ADR-0016): what a bot reads and sends with its own token, under
//! `/v1/bot/`. Its types are its own, not the client's, so a change made for the app
//! can't silently change a bot's contract; events (section 4) carry the same message type.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, ProfileImageId, Seq, UserId};

use crate::agent_offer::AgentWay;
use crate::agent_stops::BotStopDto;
use crate::interactions::ComponentDto;

/// Who wrote a message: enough to tell people from bots. Names come from the member list
/// (`members:read`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAuthorDto {
    pub id: UserId,
    pub bot: bool,
}

/// A message as a bot sees it. Plain text for now: files and GIFs aren't shown, and
/// fields added later are optional, so a bot ignores what it doesn't know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMessageDto {
    pub id: MessageId,
    pub channel_id: ChannelId,
    /// Its place in the channel; absent for a reply that is only in a thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<Seq>,
    /// The message whose thread this is a reply in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<MessageId>,
    /// The message this one answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
    pub author: BotAuthorDto,
    /// Empty once deleted.
    pub body: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub edited_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// A copy that its author passed on from elsewhere: the words are somebody else's, so don't
    /// take them for the author's own (`bot.forwarded.v1`). Nothing says whose, or from where.
    ///
    /// An older server leaves it out of every message. So whoever does something because of who
    /// wrote a message looks for [`BOT_FORWARDED`](crate::version::BOT_FORWARDED) in `features` of
    /// `GET /v1/bot/me` first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forwarded: bool,
    /// What its author chose with it, where it's an order for the agent that reads this
    /// ([`AGENTS_WAYS`](crate::version::AGENTS_WAYS)). No other bot is told. To an agent whose program
    /// doesn't name the feature, such an order looks like a deleted message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<AgentWay>,
    /// The id of the model, as [`Self::way`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The id of how hard that model thinks, as [`Self::way`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Its buttons and select, if a bot's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentDto>,
}

/// `GET /v1/bot/channels/{id}/messages?before_seq=&after_seq=&limit=`: a page of a
/// channel's history, oldest first (`messages:read`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotHistoryResponse {
    pub messages: Vec<BotMessageDto>,
    pub has_more: bool,
    /// For an agent whose program names [`AGENTS_STOP`](crate::version::AGENTS_STOP): it's stopped, so
    /// there are no messages, whatever was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<BotStopDto>,
}

/// `POST /v1/bot/channels/{id}/messages` (`messages:write`). `client_message_id` makes a
/// retry safe: the same one posts once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotPostRequest {
    pub client_message_id: ClientMessageId,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<MessageId>,
    /// Up to 5 buttons and a select (M3 slice 5); clicks come as `interaction` events
    /// with the `commands` scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentDto>,
}

/// `PATCH /v1/bot/channels/{id}/messages/{message}`: new text for one of its own
/// messages (`messages:write`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotEditRequest {
    pub body: String,
    /// New components; left out keeps them, an empty list removes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<ComponentDto>>,
}

/// Someone in the bot's workspace (`members:read`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMemberDto {
    pub id: UserId,
    pub username: String,
    pub display_name: String,
    /// Their profile picture (`GET /v1/profile-images/{id}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<ProfileImageId>,
    pub bot: bool,
}

/// The most people one [`BotReadersRequest`] may ask about.
pub const MAX_READERS_ASKED: usize = 100;

/// `POST /v1/bot/channels/{id}/readers` (`commands`): which of these people can read the
/// channel now. For a bot that keeps who answered it: someone who left the workspace or
/// lost the channel is no longer part of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotReadersRequest {
    /// At most [`MAX_READERS_ASKED`].
    pub ids: Vec<UserId>,
}

/// The answer to a [`BotReadersRequest`]: those of `ids` who can, in the order asked. It
/// doesn't say why the others can't, or whether there is such a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotReadersResponse {
    pub ids: Vec<UserId>,
}

/// `GET /v1/bot/members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMembersResponse {
    pub members: Vec<BotMemberDto>,
}
