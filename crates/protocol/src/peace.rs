//! Keeping the peace (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md,
//! `moderation.v1`): slow mode, time-outs and a raid lockdown. The server enforces all
//! three; apps only show them.
//!
//! - `PUT /v1/channels/{id}/slow-mode` ([`SetSlowModeRequest`]): `204`; those with
//!   `SetSlowMode`. Members' apps hear of it as a directory change.
//! - `PUT /v1/workspaces/{id}/timeouts/{user}` ([`TimeOutRequest`]) and `DELETE` to lift
//!   it early: `204`; those with `TimeOut`, on someone they outrank. The person hears
//!   `moderation.you`.
//! - `PUT /v1/workspaces/{id}/lockdown` ([`LockdownRequest`]) and `DELETE` to lift it:
//!   `204`, `conflict` if it was started or lifted already; those with `Lockdown`.
//!   Everyone in the workspace hears `workspace.lockdown`.
//!
//! - `GET /v1/workspaces/{id}/word-filter` ([`WordFilterResponse`]),
//!   `POST …/word-filter` ([`AddWordFilterRequest`], `201` with the entry; `name_taken`
//!   for one that matches the same as an entry there), `DELETE …/word-filter/{entry}`,
//!   `PUT …/word-filter/note` ([`FilterNoteRequest`]): those with `ManageWordFilter`.
//! - `GET /v1/workspaces/{id}/held` ([`HeldResponse`]), `POST /v1/held/{id}/release`,
//!   `DELETE /v1/held/{id}`: those with `WorkReports`, for channels they can read. They
//!   hear `held.changed`.
//!
//! A post the word filter blocks answers `filtered` with the workspace's note. One it
//! holds answers `202 Accepted` with a [`HeldDto`] (never the entry it matched) to apps on `moderation.v1`, and
//! `filtered` ("Your message is waiting for a moderator") to older ones.
//!
//! A post refused by these answers `timed_out` (with `until`), `forbidden` (someone who
//! joined in the hour before a lockdown), or `rate_limited` with the limit `slow_mode`
//! and `Retry-After`.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Shortest slow mode, in seconds (0 is off).
pub const SLOW_MODE_MIN_S: u32 = 5;
/// Longest slow mode, in seconds: 6 hours.
pub const SLOW_MODE_MAX_S: u32 = 21_600;
/// Every channel's slow mode is at least this while a lockdown lasts.
pub const LOCKDOWN_SLOW_MODE_S: u32 = 30;
/// Shortest time-out, in minutes.
pub const TIMEOUT_MIN_MINUTES: u32 = 5;
/// Longest time-out, in minutes: a week.
pub const TIMEOUT_MAX_MINUTES: u32 = 10_080;
/// Longest reason for a time-out or a lockdown, in characters.
pub const MAX_PEACE_REASON_CHARS: usize = 200;

/// Body of `PUT /v1/channels/{id}/slow-mode`: 0 (off), or
/// [`SLOW_MODE_MIN_S`]–[`SLOW_MODE_MAX_S`] seconds between one person's posts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSlowModeRequest {
    pub seconds: u32,
}

/// Body of `PUT /v1/workspaces/{id}/timeouts/{user}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeOutRequest {
    pub minutes: u32,
    #[serde(default)]
    pub reason: String,
}

/// Body of `PUT /v1/workspaces/{id}/lockdown`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockdownRequest {
    #[serde(default)]
    pub reason: String,
}

/// A lockdown going on: every invite paused, the last hour's joiners read-only, every
/// channel slowed to at least [`LOCKDOWN_SLOW_MODE_S`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockdownDto {
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Someone timed out, in `GET /v1/workspaces/{id}/timeouts` (those with `TimeOut`):
/// shown in the moderators' members list, not to everyone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeoutDto {
    pub user: crate::http::UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub until: OffsetDateTime,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// The most entries in a workspace's word filter.
pub const MAX_WORD_FILTER_ENTRIES: usize = 200;
/// Longest note a blocked sender sees, in characters.
pub const MAX_FILTER_NOTE_CHARS: usize = 200;

/// What a word-filter entry does to a message that has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterAction {
    /// Refused, with the workspace's note.
    Block,
    /// Kept from everyone until a moderator releases it.
    Hold,
    /// Sent by a newer server.
    #[serde(other)]
    Unknown,
}

impl FilterAction {
    pub fn as_str(self) -> &'static str {
        match self {
            FilterAction::Block => "block",
            FilterAction::Hold => "hold",
            FilterAction::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> FilterAction {
        match s {
            "block" => FilterAction::Block,
            "hold" => FilterAction::Hold,
            _ => FilterAction::Unknown,
        }
    }
}

/// Body of `POST /v1/workspaces/{id}/word-filter`: 2–64 characters; a trailing `*`
/// matches words that start with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddWordFilterRequest {
    pub pattern: String,
    pub action: FilterAction,
}

/// Body of `PUT /v1/workspaces/{id}/word-filter/note`: empty for the default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterNoteRequest {
    pub note: String,
}

/// One entry of a workspace's word filter, as typed (lowercased).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordFilterEntryDto {
    pub id: yapp_domain::WordFilterEntryId,
    pub pattern: String,
    pub action: FilterAction,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// `GET /v1/workspaces/{id}/word-filter`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordFilterResponse {
    pub entries: Vec<WordFilterEntryDto>,
    /// What a blocked sender sees; empty for the server's default.
    #[serde(default)]
    pub note: String,
}

/// The author's receipt for a message held for review (`202`): that it waits for a
/// moderator, never which entry it matched, so no one can probe the filter word by
/// word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldDto {
    pub id: yapp_domain::HeldMessageId,
    pub channel_id: yapp_domain::ChannelId,
    pub client_message_id: yapp_domain::ClientMessageId,
    #[serde(with = "time::serde::rfc3339")]
    pub held_at: OffsetDateTime,
}

/// A message held for review, in the moderators' list (`WorkReports`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldForReviewDto {
    pub id: yapp_domain::HeldMessageId,
    pub channel_id: yapp_domain::ChannelId,
    pub author: crate::http::UserDto,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<yapp_domain::MessageId>,
    /// The entry it matched, as typed.
    pub matched: String,
    #[serde(with = "time::serde::rfc3339")]
    pub held_at: OffsetDateTime,
}

/// `GET /v1/workspaces/{id}/held`: oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldResponse {
    pub held: Vec<HeldForReviewDto>,
}

/// `GET /v1/workspaces/{id}/timeouts`: time-outs going on, ending soonest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeoutsResponse {
    pub timeouts: Vec<TimeoutDto>,
}
