//! What kind of work agents do right now ([`AGENTS_DOING`](crate::version::AGENTS_DOING), ADR-0022,
//! 17): one small word for each job, live, such as "Reading". **A kind, and nothing of what it's
//! about:** no file, command, address, search words or other text has a place in these types.
//!
//! For an agent (`messages:write`); `404` for any other bot:
//! - `PUT /v1/bot/channels/{id}/doing/{order}` ([`SayAgentDoingRequest`]): what it does for the job that
//!   its owner's message `order` began, in that channel. `204`. Said again within [`HOLDS_FOR_S`],
//!   better every 20 s, or it's over by itself; that's told to nobody. `404` if that message doesn't
//!   begin a job of its own, `409` once the job is over, and with [`MOST_JOBS`] under way. What was said
//!   before of that job ends with such a refusal. Too often is no refusal for a job under way: the
//!   newest word counts;
//! - `DELETE` of the same: it's over. Always taken. Without a tab the agent may say something for that
//!   job again, such as when its owner asks for more after an answer. With one, over is over.
//!
//! What one agent says is taken in the order it came.
//!
//! For people, `agent.doing` ([`AgentDoing`]): to those who may read the message that began the job, on
//! connections that named the feature. When it changes, about once a second for a job at most, and at
//! once when it's over. Also as a device connects, and as its person comes to see the channel. Nobody
//! does anything until it's said.
//!
//! The server holds it in memory. It's over when the agent says so, when it or its owner may no longer be
//! there or its token is gone, when the message or the channel is deleted or the job's tab is over, and
//! when nothing was said for [`HOLDS_FOR_S`]: that's all there is to an agent's program that ended. It
//! needs no connection to the bot gateway.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, MessageId, UserId};

/// How long a word holds, in seconds. An agent says it again well before.
pub const HOLDS_FOR_S: u32 = 60;
/// The most jobs of one agent that are said at once, over all channels.
pub const MOST_JOBS: usize = 8;
/// The most helpers that are counted: this many, or more.
pub const MOST_HELPERS: u32 = 9;

/// A kind of work.
///
/// An open list. One that this build doesn't know is read as [`Working`](Self::Working), by the server
/// as well: an agent may be newer than it, and there's nothing wrong in what it does. What was sent
/// instead isn't kept or passed on. So there's no `Unknown` here as elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentDoingKind {
    Reading,
    Editing,
    /// A command.
    Running,
    Searching,
    /// Something outside its folder, such as on the web.
    LookingUp,
    Thinking,
    /// Making room in what it remembers.
    Compacting,
    /// Helpers work for it.
    Helpers,
    /// Its owner is asked something. Never what.
    WaitingForYes,
    /// Anything else.
    #[serde(other)]
    Working,
}

/// `PUT /v1/bot/channels/{id}/doing/{order}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SayAgentDoingRequest {
    pub kind: AgentDoingKind,
    /// How many helpers, with [`AgentDoingKind::Helpers`]. Read by [`helpers_of`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helpers: Option<u32>,
}

/// `agent.doing`: what the agent `agent_id` does for one job now; `doing` is left out when that's over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDoing {
    pub channel_id: ChannelId,
    /// The agent, as the author of its messages.
    pub agent_id: UserId,
    /// The message that began the job. An agent can have several jobs in one channel.
    pub order: MessageId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<AgentDoingDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDoingDto {
    pub kind: AgentDoingKind,
    /// How many helpers, by the rules of [`helpers_of`], which whoever reads it applies again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helpers: Option<u32>,
    /// Since when it does this kind of work, by the server's clock. Not since the job began.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

/// The number that goes with `kind`: only with helpers, never none of them, and [`MOST_HELPERS`] at most.
pub fn helpers_of(kind: AgentDoingKind, helpers: Option<u32>) -> Option<u32> {
    helpers
        .filter(|n| kind == AgentDoingKind::Helpers && *n > 0)
        .map(|n| n.min(MOST_HELPERS))
}
