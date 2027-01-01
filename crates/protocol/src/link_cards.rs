//! Link cards (`link_cards.v1`, docs/plans/2026-12-22-github-cards.md): a link to a public
//! pull request, issue, workflow run, commit, release or to lines of a file on GitHub, in a
//! message in a workspace's channel, shows a small card with what it is and its state; a
//! link to a video on YouTube one with its picture, title and channel. The server asks
//! GitHub and YouTube; a reader's app never does.
//!
//! - The cards are [`MessageDto::link_cards`](crate::http::MessageDto::link_cards) in
//!   history, a thread's pages and what's replayed on reconnecting. Each change goes live
//!   as `link_card.changed` ([`LinkCardsChange`]) to the channel's readers.
//! - Cards for videos reach only apps that name `link_cards.youtube.v1`, as YouTube lets
//!   nobody keep what it said for good ([`YOUTUBE_KEPT_DAYS`]). Others get the rest.
//! - `PUT /v1/channels/{id}/messages/{message_id}/link-cards/hidden`: show only the links
//!   on a message, for its sender and whoever may delete it. Answers [`LinkCardsChange`].
//! - `POST /v1/channels/{id}/link-cards/refresh`: you opened the channel, so cards last
//!   looked at a while ago are looked at again. `204`; what changed comes live.
//! - `GET /v1/channels/{id}/messages/{message_id}/link-cards/pictures/{picture_id}`: a
//!   card's picture ([`LinkCardDto::picture`]), a small JPEG, for whoever may read the
//!   message and as long as it shows that card.
//! - `PUT /v1/workspaces/{id}/link-cards` ([`SetLinkCardsRequest`]): a workspace's switch for
//!   GitHub's, for its owner and admins; off shows in
//!   [`WorkspaceDto::link_cards_off`](crate::http::WorkspaceDto::link_cards_off).
//! - `PUT /v1/workspaces/{id}/link-cards/youtube` (`link_cards.youtube.v1`): the same for
//!   YouTube's, and
//!   [`WorkspaceDto::youtube_cards_off`](crate::http::WorkspaceDto::youtube_cards_off).
//!
//! A channel may have a repository (`channel.repository.v1`): `#123` in its messages, by
//! anyone, is then a link to that issue or pull request. The app finds the numbers itself
//! (`yapp_domain::number_spans`) and asks for a title only when someone wants to see it.
//!
//! - `PUT /v1/channels/{id}/repository` ([`SetChannelRepositoryRequest`]): choose it, for those
//!   who may manage webhooks and can read the channel. `204`; it shows in
//!   [`ChannelDto::repository`](crate::http::ChannelDto::repository).
//! - `GET /v1/channels/{id}/repository/{number}`: what `#number` there is
//!   ([`NumberResponse`]), for the channel's readers. It waits a few seconds for GitHub.
//!
//! Text in a card is a stranger's: the server cuts it to one bounded line with nothing
//! hidden in it, and an app draws it as plain text, never as markup.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, LinkPictureId, MessageId};

/// The most links in one message that get a card.
pub const MAX_LINK_CARDS: usize = 3;
/// How long YouTube lets anyone keep what it said about a video without asking again.
pub const YOUTUBE_KEPT_DAYS: i64 = 30;
/// The most lines of a file on a card.
pub const MAX_FILE_LINES: usize = 10;

/// What a link leads to, as GitHub or YouTube said at `as_of`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCardDto {
    /// The item's page, `https://github.com/…` or, for a video, `https://www.youtube.com/…`,
    /// built by the server.
    pub url: String,
    pub kind: LinkCardKind,
    /// `owner/name`; empty for a video.
    pub repo: String,
    /// The pull request's or issue's number, or the run's (as GitHub counts a workflow's
    /// runs, not the long id in its address). `0` for what goes by a `name`.
    pub number: u64,
    /// Its title: a commit's first line, a file's path.
    pub title: String,
    pub state: LinkCardState,
    /// Who has the issue or pull request: their GitHub names, at most ten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignees: Vec<String>,
    /// A run's workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// The branch a run ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// What it goes by where that's no number: a commit's short id, a release's tag, and for
    /// a file the branch, tag or commit it's from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Who wrote the commit or made the release, or a video's channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The lines of the file that were linked to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<FileLinesDto>,
    /// A video's picture, from this server: the reader's app asks nobody else for it. None if
    /// it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<LinkPictureId>,
    /// When GitHub or YouTube last said so. It stays as it was while they can't be asked. A
    /// video's card isn't kept or shown once this is 30 days ago ([`YOUTUBE_KEPT_DAYS`]).
    #[serde(with = "time::serde::rfc3339")]
    pub as_of: OffsetDateTime,
}

impl LinkCardDto {
    /// Whether `other` says the same, whenever each was looked at.
    pub fn says_the_same(&self, other: &LinkCardDto) -> bool {
        let at = OffsetDateTime::UNIX_EPOCH;
        let undated = |c: &LinkCardDto| LinkCardDto {
            as_of: at,
            ..c.clone()
        };
        undated(self) == undated(other)
    }
}

/// Lines `first` to `last` of a file, counted from one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileLinesDto {
    pub first: u32,
    pub last: u32,
    /// The first [`MAX_FILE_LINES`] of them, each cut to a length, with nothing hidden.
    pub text: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkCardKind {
    PullRequest,
    Issue,
    /// A workflow run.
    Run,
    Commit,
    Release,
    /// Lines of a file.
    File,
    /// A video on YouTube.
    #[serde(rename = "youtube")]
    YouTube,
    /// Something a newer server has cards for: not shown.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkCardState {
    Open,
    /// A pull request not ready for review.
    Draft,
    Merged,
    Closed,
    /// An issue closed without being done.
    NotPlanned,
    /// A run that hasn't started.
    Waiting,
    Running,
    Passed,
    Failed,
    TimedOut,
    Cancelled,
    Skipped,
    /// A run that ended in a way without a word of its own here: never taken for passed.
    Finished,
    Released,
    /// A release its makers don't call ready.
    PreRelease,
    /// A commit, a file or a video: it has no state to show.
    Plain,
    /// One a newer server knows: the card shows without it.
    #[serde(other)]
    Unknown,
}

impl LinkCardState {
    /// Whether it seldom changes any more, so it's looked at less often.
    pub fn is_settled(self) -> bool {
        !matches!(
            self,
            LinkCardState::Open
                | LinkCardState::Draft
                | LinkCardState::Waiting
                | LinkCardState::Running
                | LinkCardState::Unknown
        )
    }
}

/// What `link_card.changed` carries, and what hiding a message's cards answers: the
/// message's cards at `rev`, all of them (none: only the links show). Apply it unless
/// what you hold is from a newer `rev`; the same `rev` can come again with a newer
/// `as_of`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCardsChange {
    pub channel_id: ChannelId,
    pub message_id: MessageId,
    pub rev: u64,
    pub cards: Vec<LinkCardDto>,
}

/// Body of `PUT /v1/channels/{id}/repository`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetChannelRepositoryRequest {
    /// `owner/name`, or `null` for none; never left out, which would read as `null`.
    #[serde(deserialize_with = "Option::deserialize")]
    pub repository: Option<String>,
}

/// What a number in a channel's messages leads to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberResponse {
    /// The issue or pull request; none for one that isn't there or isn't public (nobody is
    /// told which), and while GitHub can't be asked.
    pub card: Option<LinkCardDto>,
}

/// Body and answer of `PUT /v1/workspaces/{id}/link-cards`, and of the same for YouTube.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetLinkCardsRequest {
    pub enabled: bool,
}
