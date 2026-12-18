//! Polls (#161): a poll is part of a message. Its question is the message's `body`, so
//! apps that don't know polls show the question as text, and search finds it; the
//! options, counts and end are [`MessageDto::poll`](crate::http::MessageDto::poll).
//!
//! - Post one with [`PostMessageRequest::poll`](crate::http::PostMessageRequest::poll).
//! - Vote with `PUT /v1/channels/{id}/messages/{message_id}/poll/votes/{option_id}` and
//!   take it back with `DELETE` on the same path; both answer [`PollResponse`].
//! - The author closes it early with `POST …/poll/close` ([`PollResponse`]), and edits
//!   it with `PATCH …/poll` ([`EditPollRequest`], answered with the message).
//! - Who voted for what: `GET …/poll/voters` ([`PollVotersResponse`]), for anyone who
//!   can read the channel. A later anonymous poll will refuse it.
//!
//! Voting needs what posting needs (read and post access) and counts against your
//! per-account limit. Each change goes live as `poll.changed` to everyone reading the
//! channel.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{PollChoice, PollOptionId, UserId};

use crate::http::UserDto;

/// A poll to post with a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPoll {
    /// Becomes the message's text: the message's own `body` must be blank.
    pub question: String,
    /// 2–10 options, in the order they're shown.
    pub options: Vec<String>,
    #[serde(default, deserialize_with = "crate::strict::known")]
    pub choice: PollChoice,
    /// Ends on its own this many seconds after it's posted (a minute to 30 days); never,
    /// if left out (the author can still close it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_in_secs: Option<u64>,
}

/// A message's poll, as the person receiving it sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollDto {
    pub options: Vec<PollOptionDto>,
    pub choice: PollChoice,
    /// When it ends, or ended (it may have been closed early). Left out: it runs until
    /// its author closes it.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub ends_at: Option<OffsetDateTime>,
    /// It took its last vote when this was sent: closed early, or past `ends_at` by the
    /// server's clock. A poll that's open can still pass `ends_at` later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// How many people voted (one person may have picked several options).
    pub voters: u32,
    /// Your picks, in answers sent to you alone. Left out of frames everyone shares,
    /// meaning "this doesn't say": keep what you hold (none for a poll you didn't have).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<Vec<PollOptionId>>,
}

impl PollDto {
    /// Whether it takes no more votes at `now`.
    pub fn is_closed_at(&self, now: OffsetDateTime) -> bool {
        self.closed || self.ends_at.is_some_and(|end| end <= now)
    }

    /// All the votes cast (each person counts once per option they picked).
    pub fn votes(&self) -> u32 {
        self.options.iter().map(|o| o.votes).sum()
    }

    /// The same poll, without what only you should see.
    pub fn shared(&self) -> PollDto {
        PollDto {
            mine: None,
            ..self.clone()
        }
    }
}

/// One option and how many people picked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollOptionDto {
    pub id: PollOptionId,
    pub text: String,
    pub votes: u32,
}

/// Answer to voting, taking a vote back and closing: the poll afterwards as you see it,
/// and the message's revision then (so a client can tell it from older and newer news).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollResponse {
    pub poll: PollDto,
    pub rev: u64,
}

/// `PATCH /v1/channels/{id}/messages/{message_id}/poll`: the author's new question, and
/// new options while nobody has voted yet. Once someone has, sending options is refused
/// (`poll_locked`): only the question can change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditPollRequest {
    pub question: String,
    /// The options, all of them, replacing the old ones (with new ids). Left out keeps
    /// them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
}

/// `GET …/poll/voters`: who picked each option, in the poll's order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollVotersResponse {
    pub options: Vec<OptionVoters>,
}

/// The people who picked one option, first vote first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionVoters {
    pub option_id: PollOptionId,
    pub voters: Vec<UserDto>,
}

/// What `poll.changed` carries: the poll's counts at `rev` (without `mine`), and what
/// changed. Apply it only if `rev` is newer than the poll you hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollChange {
    pub channel_id: yapp_domain::ChannelId,
    pub message_id: yapp_domain::MessageId,
    pub rev: u64,
    pub poll: PollDto,
    /// Someone's picks changed, so your own devices can follow yours. Left out when the
    /// poll was closed (and, later, for anonymous polls).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vote: Option<VoteDto>,
}

/// One person's picks after they voted or took a vote back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoteDto {
    pub user_id: UserId,
    pub choices: Vec<PollOptionId>,
}
