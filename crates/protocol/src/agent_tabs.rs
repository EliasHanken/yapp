//! The tabs that agents make for their jobs ([`AGENTS_TAB`](crate::version::AGENTS_TAB), ADR-0022,
//! 14): one beside the chat, named after the job, that says how it stands and which files changed.
//! To an app it's a panel like any other ([`crate::panels`]), with [`PanelDto::job`](crate::panels::PanelDto::job).
//!
//! The agent sends what's known, never blocks: the server makes the page of it, so what the AI wrote
//! stands only where that belongs, and there are no buttons, addresses or lines of code on it.
//!
//! For an agent (`messages:write`), where somebody who manages the channel allowed it; `403` if they
//! didn't, `404` for any other bot:
//! - `POST /v1/bot/channels/{id}/tabs` ([`MakeTabRequest`], [`SetPanelResponse`](crate::panels::SetPanelResponse)):
//!   a tab for the job that its owner's message began. Asked twice, it's the same one. `409` if there's
//!   no room, or that job is over;
//! - `PUT /v1/bot/channels/{id}/tabs/{order}` ([`JobPage`], the same answer): how it stands now, every
//!   minute at least. `404` once somebody took the tab out, `409` once the job is over;
//! - `POST /v1/bot/channels/{id}/tabs/{order}/end` ([`EndTabRequest`]): the rest is as it was. For a
//!   program that doesn't know any more what stood there.
//!
//! For people:
//! - `GET /v1/channels/{id}/agent-tabs` ([`TabAgentsResponse`]) and `PUT …/agent-tabs/{installation}`
//!   ([`AllowTabsRequest`], [`TabAgentDto`]), for who may manage the channel: which agents may. Taking
//!   it back takes their tabs out of the channel;
//! - `PUT /v1/channels/{id}/panels/{installation}/{panel_id}/kept` ([`KeepTabRequest`],
//!   [`PanelDto`](crate::panels::PanelDto)), for those and for the agent's owner. They may take the tab
//!   out too, as any panel.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{DocId, DocPictureId, InstallationId, Known, MessageId, UserId};

use crate::http::UserDto;

/// The longest name of a job, which is its tab's.
pub const JOB_TITLE_CHARS: usize = 60;
pub const JOB_STEPS: usize = 30;
/// The most files that are named. The others are counted ([`JobFiles::more`]).
pub const JOB_FILES: usize = 20;
/// The most pages and pictures that are named as what came of a job, and the longest word on one.
pub const JOB_MADE: usize = 4;
pub const JOB_MADE_CHARS: usize = 80;
/// For how many seconds a page of a job that goes on holds. Older than that, it's shown as quiet.
pub const HOLDS_FOR_S: u32 = 60;

/// `POST /v1/bot/channels/{id}/tabs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakeTabRequest {
    /// Its owner's message that began the job, in this channel. The tab goes by it.
    pub order: MessageId,
    /// What the job is called, in the AI's words. It stays.
    pub title: String,
    pub page: JobPage,
}

/// `PUT /v1/bot/channels/{id}/tabs/{order}`: a job as it stands now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobPage {
    #[serde(deserialize_with = "crate::strict::known")]
    pub how: JobHow,
    /// How long it took, once it's over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_s: Option<u32>,
    /// What comes of it, or came, in one sentence of the AI's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    /// What nobody checked, in the AI's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_checked: Option<String>,
    /// The AI's plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<JobStep>,
    /// Nothing if they couldn't be compared, as in a folder that's too big.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<JobFiles>,
    /// What came of it in Docs so far, in the order to show it: [`JOB_MADE`] at most. Only a server with
    /// [`AGENTS_TAB_2`](crate::version::AGENTS_TAB_2) takes it. One named for the first time has to
    /// be a page that the agent may read now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<JobMade>,
}

/// A page that came of a job, or a picture on it. Only which one: each reader is told its title by
/// the server, if they see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobMade {
    pub doc: DocId,
    /// One that this page shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<DocPictureId>,
    /// What one sees there, in the AI's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

/// How a job stands, by the program that runs the agent. Never the AI's own word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobHow {
    Working,
    /// A question waits for its owner.
    Waiting,
    Done,
    /// Its owner stopped it.
    Stopped,
    /// The program that runs the agent ended in the middle.
    CutOff,
    /// It's over, and not all of it is done.
    Unfinished,
    /// Never sent, and refused.
    #[serde(other)]
    Unknown,
}

impl JobHow {
    pub fn is_over(self) -> bool {
        !matches!(self, JobHow::Working | JobHow::Waiting)
    }
}

impl Known for JobHow {
    fn is_known(&self) -> bool {
        *self != JobHow::Unknown
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobStep {
    pub title: String,
    #[serde(deserialize_with = "crate::strict::known")]
    pub how: StepHow,
    /// The number of the helper that does it, from 1 to [`MOST_HELPERS`](crate::agent_doing::MOST_HELPERS),
    /// by what the AI says. Nothing if the agent does it itself. A number alone, never a name
    /// (ADR-0022, 17). Only a server with [`AGENTS_TAB_2`](crate::version::AGENTS_TAB_2) takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<u32>,
    /// It's `past`, and didn't work, by what the AI says. It isn't counted as done. Only a server with
    /// [`AGENTS_TAB_2`](crate::version::AGENTS_TAB_2) takes this and `instead`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// The number of the step that was done for this one, which failed: a later one. The first step
    /// is 1, as on the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead: Option<u32>,
    /// How far it is, where the agent truly has a count. Left out otherwise, never guessed. Only a
    /// server with [`AGENTS_TAB_2`](crate::version::AGENTS_TAB_2) takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<StepCount>,
}

/// So many of so many, as 18 of 40 files: at least one, and [`MOST_COUNTED`] at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepCount {
    /// Never more than `of`.
    pub done: u32,
    pub of: u32,
}

/// The most that a [`StepCount`] goes to.
pub const MOST_COUNTED: u32 = 1_000_000;

/// Where the AI is with a step, by what it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepHow {
    Past,
    Now,
    Open,
    /// Never sent, and refused.
    #[serde(other)]
    Unknown,
}

impl Known for StepHow {
    fn is_known(&self) -> bool {
        *self != StepHow::Unknown
    }
}

/// The files that differ from how they were at the start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobFiles {
    /// [`JOB_FILES`] at most.
    pub named: Vec<JobFile>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: u32,
    /// Others may have changed, in folders where it isn't sure what's private. How many isn't said.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub others: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// One file. **Never what's in it.**
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobFile {
    /// Where it is in the agent's folder: `src/settings.js`.
    pub name: String,
    #[serde(deserialize_with = "crate::strict::known")]
    pub is: FileIs,
    /// Nothing for one that isn't text, or too long to compare.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<LinesChanged>,
    /// Why it changed, in the AI's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIs {
    New,
    Changed,
    Deleted,
    /// Never sent, and refused.
    #[serde(other)]
    Unknown,
}

impl Known for FileIs {
    fn is_known(&self) -> bool {
        *self != FileIs::Unknown
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinesChanged {
    pub new: u32,
    pub gone: u32,
}

/// `POST /v1/bot/channels/{id}/tabs/{order}/end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndTabRequest {
    /// `stopped`, `cut_off` or `unfinished`.
    #[serde(deserialize_with = "crate::strict::known")]
    pub how: JobHow,
}

/// What a tab says of its job besides its page
/// ([`PanelDto::job`](crate::panels::PanelDto::job)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelJobDto {
    /// The message that began it. What the agent answers there is about this job.
    pub order: MessageId,
    /// Whose agent it is.
    pub owner: UserId,
    /// Nothing changes on it any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
    /// Somebody said that it stays.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
    /// When it goes by itself, once the job is over and unless it's kept. It can go sooner, when
    /// another job needs the room.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub goes_at: Option<OffsetDateTime>,
}

/// What an app is told of a job beside its page, to draw it better
/// ([`PanelAnswer::Page::job`](crate::panels::PanelAnswer::Page::job)). The page says the same in
/// fewer words, for apps that don't know this.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobDto {
    /// The AI's plan, also once all of it is done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<JobStepDto>,
    #[serde(default, skip_serializing_if = "JobMadeDto::is_empty")]
    pub made: JobMadeDto,
}

/// What came of a job, as far as this reader sees it at this moment. It changes without the page's
/// `rev`, so it's in every answer
/// ([`PanelAnswer::Unchanged::made`](crate::panels::PanelAnswer::Unchanged::made)).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobMadeDto {
    /// In the agent's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<MadePageDto>,
    /// How many more there are that this reader can't see, or that are gone. Which of the two isn't
    /// said.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hidden: u32,
}

impl JobMadeDto {
    pub fn is_empty(&self) -> bool {
        *self == JobMadeDto::default()
    }
}

/// A page that came of a job, and the picture on it that's meant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadePageDto {
    pub doc: DocId,
    /// What it's called in Docs now, which may be nothing. Never the agent's word.
    pub title: String,
    /// Nothing if the page alone is meant, or doesn't show it any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<DocPictureId>,
    /// What one sees there, in the AI's words. Left out with a picture that's gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

/// One step of a job. The title is the AI's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobStepDto {
    pub title: String,
    /// `past` for one that failed, so look at that first.
    pub how: StepStands,
    /// The number of the helper that does it, as the AI says. Nothing if the agent does it itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<u32>,
    /// It didn't work, as the AI says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// The number of the later step that was done for it, if it failed. The first step is 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead: Option<u32>,
    /// How far it is, as the AI says, where it has a count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<StepCountDto>,
}

/// So many of so many: `of` is never 0, and `done` never more than it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepCountDto {
    pub done: u32,
    pub of: u32,
}

/// How a step stands in its job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStands {
    Past,
    /// Only while the job goes on.
    Now,
    /// The job is over, and it was at this one.
    Unfinished,
    Open,
    /// One a newer server knows.
    #[serde(other)]
    Unknown,
}

/// `GET /v1/channels/{id}/agent-tabs`: the agents that are in the channel, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabAgentsResponse {
    pub agents: Vec<TabAgentDto>,
}

/// An agent, and whether it may make tabs in the channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabAgentDto {
    pub installation_id: InstallationId,
    pub bot: UserDto,
    pub owner: UserDto,
    pub allowed: bool,
}

/// `PUT /v1/channels/{id}/agent-tabs/{installation}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowTabsRequest {
    pub allowed: bool,
}

/// `PUT /v1/channels/{id}/panels/{installation}/{panel_id}/kept`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepTabRequest {
    pub kept: bool,
}
