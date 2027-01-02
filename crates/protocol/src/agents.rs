//! Agents ([`AGENTS`](crate::version::AGENTS), docs/plans/2026-12-29-agents-server.md): a bot that
//! somebody's AI tool speaks through. It's in a workspace, and of the docs there it sees only the
//! pages its owner let it into, and those only while its owner does. In channels it's like any
//! other bot so far.
//!
//! For people:
//! - `POST /v1/workspaces/{id}/agents` ([`MakeAgentRequest`], [`MadeAgentResponse`]), for who may
//!   manage apps there and make some. Whoever makes it owns it;
//! - `GET /v1/workspaces/{id}/agents` ([`AgentsResponse`]), for every member;
//! - `POST /v1/agents/{bot}/link` ([`LinkAgentRequest`]), for its owner: another computer, or the
//!   same one after they changed their password, which takes the agent's token;
//! - `PUT /v1/agents/{bot}/places` ([`LetAgentInRequest`]), for its owner, and `DELETE
//!   /v1/agents/{bot}/places/docs/{doc}`, also for who says who sees that page. Both are answered
//!   with the agent.
//!
//! `GET /v1/bot/me` tells the agent whose it is (`owner`, which no other bot has).
//!
//! Letting one in to write (`may: "write"`) and its changes are
//! [`AGENTS_WRITE`](crate::version::AGENTS_WRITE).
//!
//! For the agent, with its bot's token and `docs:read`; `404` for any other bot:
//! - `GET /v1/bot/docs` ([`AgentDocsResponse`]): the pages it sees;
//! - `GET /v1/bot/docs/{id}` ([`AgentDocResponse`]): one of them. `404` for one it doesn't see, as
//!   for one that doesn't exist;
//! - `POST /v1/bot/docs/{id}/edits` ([`ChangeDocRequest`], [`ChangedDocResponse`]), with `docs:write`
//!   too: change what the page says, where it was let in to write and its owner may. All of the
//!   changes are made or none, on the page as it is then. `409 words_changed` if words it names
//!   don't stand there exactly once, `409 task_taken` if somebody has a task;
//! - `POST /v1/bot/docs` ([`MakePageRequest`], [`AgentDocDto`]), with `docs:write` too: a new page
//!   inside one that it may change, seen by whoever sees that one;
//! - `POST /v1/bot/docs/{id}/pictures`, the file as the body, answered with
//!   [`DocPictureDto`](crate::docs::DocPictureDto): a picture for a page it may change. It shows
//!   once the page's text names it by its [`picture_address`](crate::docs::picture_address).
//!
//! The last two are [`AGENTS_PAGES`](crate::version::AGENTS_PAGES).
//!
//! Its computer is linked by a code, traded as for an app that was made ([`crate::making`]).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, DocChange, DocEditId, DocId, InstallationId, Known};

use crate::agent_offer::{AgentModelDto, AgentWay};
use crate::agent_stops::{AgentStopDto, AgentsStoppedDto};
use crate::http::{Redacted, UserDto};
use crate::making::LinkCodeDto;

/// The longest its owner's name for its computer may be.
pub const COMPUTER_LABEL_CHARS: usize = 40;

/// `POST /v1/workspaces/{id}/agents`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakeAgentRequest {
    pub name: String,
    /// What its owner calls the computer it's on, for themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_label: Option<String>,
    /// What it may do: `docs:read`, `docs:write`, `messages:read` and `messages:write`.
    pub scopes: Vec<String>,
    /// Your password: a stolen session alone can't make an agent that outlives it.
    pub password: String,
    /// Your two-step code, when two-step sign-in is on. Used up as at sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl std::fmt::Debug for MakeAgentRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MakeAgentRequest")
            .field("name", &self.name)
            .field("computer_label", &self.computer_label)
            .field("scopes", &self.scopes)
            .field("password", &Redacted)
            .field("code", &self.code.as_ref().map(|_| Redacted))
            .finish()
    }
}

/// `POST /v1/agents/{bot}/link`: a new code that links a computer to your agent, answered with
/// [`LinkCodeDto`]. The computer it has goes on until the code is used.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkAgentRequest {
    /// As in [`MakeAgentRequest`].
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl std::fmt::Debug for LinkAgentRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkAgentRequest")
            .field("password", &Redacted)
            .field("code", &self.code.as_ref().map(|_| Redacted))
            .finish()
    }
}

/// The new agent, and the code that links a computer to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeAgentResponse {
    pub agent: AgentDto,
    pub link: LinkCodeDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsResponse {
    pub agents: Vec<AgentDto>,
    /// Somebody stopped them all, and they begin nothing ([`crate::agent_stops`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<AgentsStoppedDto>,
}

/// An agent, as whoever asks may see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDto {
    pub bot: UserDto,
    pub installation_id: InstallationId,
    pub owner: UserDto,
    /// Its computer is there now.
    pub connected: bool,
    /// When its computer was last heard, if ever.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub heard_at: Option<OffsetDateTime>,
    /// Somebody switched it off, so it does nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// How it took the last stop of all agents here, while that holds or wasn't answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<AgentStopDto>,
    /// For its owner alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_label: Option<String>,
    /// Where it was let in, of the places that whoever asks can see.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<AgentPlaceDto>,
    /// What it may do at all, as it was made. Empty from a server without
    /// [`AGENTS_WRITE`](crate::version::AGENTS_WRITE).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    /// The channel where it takes orders, as its program says, for those who read that one. This and
    /// what follows is [`AGENTS_WAYS`](crate::version::AGENTS_WAYS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ChannelId>,
    /// What its owner may choose with an order there, for them alone, as all that follows. None: there's
    /// nothing to choose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<AgentWay>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<AgentModelDto>,
    /// The id of the model it takes when none is chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual_model: Option<String>,
    /// The id of the model for what's small, and of the one for what's hard, if its owner said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_model: Option<String>,
    /// What its computer is called there. [`Self::computer_label`] is what was typed here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
}

/// What an agent may do in a place. Never more than its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMay {
    Read,
    /// Read, and change what a page says.
    Write,
    /// More than this build knows of.
    #[serde(other)]
    Unknown,
}

impl Known for AgentMay {
    fn is_known(&self) -> bool {
        *self != AgentMay::Unknown
    }
}

/// A place an agent was let into. A newer server may name one this build doesn't know: then it
/// has no `doc_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPlaceDto {
    /// That page, and what's in it but for what's closed there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_id: Option<DocId>,
    pub may: AgentMay,
}

/// An agent that reads a page, on that page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHereDto {
    pub bot: UserDto,
    pub owner: UserDto,
    /// What it was let into: the page itself, or one that it's in.
    pub let_into: DocId,
    pub may: AgentMay,
}

/// `PUT /v1/agents/{bot}/places`: let it into a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LetAgentInRequest {
    pub doc_id: DocId,
    pub may: AgentMay,
}

/// The most a picture may weigh that an agent adds to a page.
pub const MAX_AGENT_PICTURE_BYTES: u64 = 5 * 1024 * 1024;

/// A page, as an agent that sees it is told of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDocDto {
    pub id: DocId,
    pub title: String,
    #[serde(with = "time::serde::rfc3339")]
    pub changed_at: OffsetDateTime,
    /// It may change what the page says now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_change: bool,
}

/// `GET /v1/bot/docs`: by title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDocsResponse {
    pub docs: Vec<AgentDocDto>,
}

/// `GET /v1/bot/docs/{id}`: the page as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDocResponse {
    #[serde(flatten)]
    pub doc: AgentDocDto,
    /// All of it, in Markdown.
    pub text: String,
}

/// `GET /v1/bot/docs/{id}/readers` and `GET /v1/bot/channels/{id}/readers`: who reads that now. Only
/// how many and whether it's the same ones, never who.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentReadersDto {
    /// People, without bots.
    pub people: u32,
    /// It's open to everybody in the workspace, and to whoever comes later. A channel that somebody is
    /// kept out of isn't.
    pub everyone: bool,
    /// The same for this agent as long as the same people read this very page or channel. It says
    /// nothing about them, nor that two pages or channels have the same.
    pub digest: String,
    /// Of a page: those it's in that the agent sees too, from the inside out. Whoever sees a page sees
    /// all of these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub above: Vec<DocId>,
}

/// `POST /v1/bot/docs/{id}/edits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeDocRequest {
    /// A new one for each request. Sent again with the same one, as after a lost answer, it's
    /// done once and answered as before.
    pub request_id: DocEditId,
    /// 1 to 20, each made on what the one before leaves.
    pub changes: Vec<DocChange>,
}

/// The page has the changes in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedDocResponse {
    /// Of the page's edit with them in it, or its newest if there was nothing to change.
    pub number: u64,
}

/// `POST /v1/bot/docs`: make a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakePageRequest {
    /// A new one for each page. Sent again with the same one, as after a lost answer, no other
    /// page is made, and it's answered with the one there is.
    pub request_id: DocEditId,
    /// The page that it's made in, which the agent may change.
    pub parent: DocId,
    pub title: String,
    /// What it says, in Markdown.
    #[serde(default)]
    pub text: String,
}
