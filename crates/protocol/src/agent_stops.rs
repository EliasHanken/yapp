//! Stopping agents, all at once ([`AGENTS_STOP`](crate::version::AGENTS_STOP), ADR-0022, 20).
//!
//! For people:
//! - `POST /v1/agents/stop` ([`MyAgentsResponse`]): everything your own agents do ends, in every
//!   workspace, and what waits is dropped. An order after it works as usual. `GET` of the same says
//!   how far that is. Codes that wait for a computer are gone with both stops;
//! - `POST /v1/workspaces/{id}/agents/stop` ([`AgentsResponse`](crate::agents::AgentsResponse)), for
//!   who may manage apps there: the same for all agents there, and none begins anything until
//! - `POST /v1/workspaces/{id}/agents/go-on` ([`AgentsGoOnRequest`], answered the same), for the same
//!   people. `409` if that isn't the stop that holds any more: somebody stopped them again.
//!
//! None asks for a password. An agent that was stopped there has its
//! [`stop`](crate::agents::AgentDto::stop), and `GET /v1/workspaces/{id}/agents` says to every member
//! that they're [`stopped`](crate::agents::AgentsResponse::stopped).
//!
//! For an agent's program, which names the feature in
//! [`FEATURES_HEADER`](crate::version::FEATURES_HEADER):
//! - a page of a channel's history has the [`stop`](crate::bot::BotHistoryResponse::stop) and no
//!   messages, until the program answered it, and as long as the workspace's agents are stopped;
//! - `POST /v1/bot/stops/{id}` ([`SayAgentStopRequest`]), answered with `204`: that it heard that very
//!   stop, and then that everything ended. `404` if a newer one came, or it was never handed over.
//!
//! A program that doesn't name it has its history refused (`agents_stopped`), which ends what it does.
//! While a workspace's agents are stopped everything else of theirs is refused the same way, but for
//! the last word in what was there before: one change each of a few of its messages, without
//! components, at most [`LAST_WORD_CHARS`] long and soon after the stop was handed over, and the end
//! of a job's tab.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AgentStopId, Known, Seq, WorkspaceId};

use crate::http::UserDto;

/// How long an agent counts as asked, or as stopping after it said so, before it's said that it didn't
/// answer. In seconds.
pub const ANSWERS_WITHIN_S: u32 = 30;
/// The longest a stopped agent's last word in one of its messages may be.
pub const LAST_WORD_CHARS: usize = 500;
/// So many of its messages get one.
pub const MOST_LAST_WORDS: usize = 5;
/// For so long after the stop was handed over, in seconds.
pub const LAST_WORDS_FOR_S: u32 = 10 * 60;

/// What's known of an agent that was told to stop. Never that it did: only that its program says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStopHow {
    /// It was asked just now.
    Asked,
    /// Its program said just now that it heard, and something of it still runs.
    Stopping,
    /// Its program said that everything ended, for this very stop.
    SaysStopped,
    /// It didn't answer so far, or said that it heard and nothing since. It may still be at work.
    NoAnswer,
    /// No computer is linked to it, so there's none to answer.
    NoComputer,
    /// Somebody switched it off. The server hears nothing of it: whether something still runs on its
    /// computer isn't known.
    Off,
    /// Something this build doesn't know. Not that it stopped.
    #[serde(other)]
    Unknown,
}

impl Known for AgentStopHow {
    fn is_known(&self) -> bool {
        *self != AgentStopHow::Unknown
    }
}

/// A stop, as it stands for one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStopDto {
    pub id: AgentStopId,
    pub how: AgentStopHow,
    #[serde(with = "time::serde::rfc3339")]
    pub asked_at: OffsetDateTime,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub answered_at: Option<OffsetDateTime>,
}

/// All agents of a workspace are stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsStoppedDto {
    /// What [`AgentsGoOnRequest`] names.
    pub stop: AgentStopId,
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    /// Missing if their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<UserDto>,
}

/// `POST /v1/workspaces/{id}/agents/go-on`: turn them on again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentsGoOnRequest {
    /// The one that you saw. A newer one holds on.
    pub stop: AgentStopId,
}

/// `POST` and `GET /v1/agents/stop`: all agents of yours, wherever they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyAgentsResponse {
    pub agents: Vec<MyAgentDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyAgentDto {
    pub workspace_id: WorkspaceId,
    pub bot: UserDto,
    /// As on [`AgentDto`](crate::agents::AgentDto).
    pub connected: bool,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub heard_at: Option<OffsetDateTime>,
    /// The last time that you stopped all of yours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<AgentStopDto>,
}

/// `POST /v1/bot/stops/{id}`: an agent's program heard of that stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SayAgentStopRequest {
    /// Nothing of it runs or waits any more. That's never taken back. Until then it says every few
    /// seconds that it's at it.
    pub over: bool,
}

/// A stop, as the agent's program gets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotStopDto {
    pub id: AgentStopId,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// Its owner stopped all of theirs. Otherwise somebody stopped all in the workspace.
    pub by_owner: bool,
    /// What people read of who did, if it wasn't its owner and they're still there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// It lasts until somebody turns the workspace's agents on again. Without this an order that comes
    /// after it counts. What an agent would begin by itself doesn't, after its owner's stop: that
    /// waits until the owner turns it on again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lasts: bool,
    /// The last message of this channel that came before it. None of them is an order any more.
    pub up_to: Seq,
}
