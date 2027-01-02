//! Stop for all of somebody's agents at once ([`AGENTS_STOP`](crate::version::AGENTS_STOP), ADR-0022,
//! 6): what they do ends, and nothing begins until their owner writes the next order.
//!
//! For people, each their own agents, in every community they have one:
//! - `POST /v1/account/agents/stop`: stop them. Codes that wait for a computer are gone too. Answered
//!   with [`AgentStopsResponse`], before any of them has heard of it;
//! - `GET /v1/account/agents/stop`: how the last Stop stands.
//!
//! For an agent (`messages:read`):
//! - it's told with each page of a channel it reads ([`BotHistoryResponse::stop`]), until it says that
//!   it has stopped, if its program names the feature in
//!   [`FEATURES_HEADER`](crate::version::FEATURES_HEADER);
//! - `PUT /v1/bot/stop` ([`SayAgentStopRequest`]), answered with `204`: that it heard, and then that
//!   nothing runs any more. `404` for any other bot, and for a Stop that isn't its last.
//!
//! **Only the agent's own word makes one "stopped".** The server can't see a computer, so an agent that
//! says nothing is never shown as stopped.
//!
//! [`BotHistoryResponse::stop`]: crate::bot::BotHistoryResponse::stop

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AgentStopId, WorkspaceId};

use crate::http::UserDto;

/// How a Stop stands with one agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStopState {
    /// It hasn't said that it heard. What it does may go on.
    Asked,
    /// It heard, and something of it still runs.
    Stopping,
    /// It said that nothing runs any more.
    Stopped,
    /// It has no computer that could do anything.
    NoComputer,
    /// Somebody switched it off in its community. The server takes nothing from it, and hears nothing:
    /// whether something still runs on its computer isn't known.
    Off,
    /// One that this build doesn't know.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStopsResponse {
    /// Those of yours that were asked to stop last, oldest first.
    pub agents: Vec<AgentStopDto>,
}

/// One of your agents that was asked to stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStopDto {
    pub bot: UserDto,
    pub workspace_id: WorkspaceId,
    #[serde(with = "time::serde::rfc3339")]
    pub asked_at: OffsetDateTime,
    pub state: AgentStopState,
    /// When its computer was last heard, if ever. It's noted once a minute.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub heard_at: Option<OffsetDateTime>,
}

/// What an agent's program is told: its owner says stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotStopDto {
    pub id: AgentStopId,
    /// What was asked of it until then is over, and doesn't begin.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
}

/// `PUT /v1/bot/stop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SayAgentStopRequest {
    /// [`BotStopDto::id`].
    pub id: AgentStopId,
    /// Nothing that it began runs any more. It's never taken back.
    pub over: bool,
}
