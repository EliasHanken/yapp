//! Remind me (`reminders.v1`, beta slice 9): a reminder about a message, for you alone.
//!
//! - Set one with `PUT /v1/channels/{id}/messages/{message_id}/reminder`
//!   ([`SetReminderRequest`], answered with [`ReminderDto`]). One per message: setting
//!   it again moves it (and makes a due one wait again).
//! - Your reminders, due ones first: `GET /v1/reminders` ([`RemindersResponse`]).
//! - Clear one (done, or not wanted) with `DELETE` on the same path; clearing one that
//!   isn't there is fine.
//!
//! The server keeps them, so a reminder comes due once, at its time, even with every
//! app closed; your devices hear of every change as `reminders.changed` and read the
//! list again. A reminder shows only while you can read its message: one on a message
//! deleted, or in a channel you've left, is dropped without coming due, and never
//! listed. "Only if nobody replies" ([`SetReminderRequest::only_if_no_reply`]) is for
//! your own messages: at its time, if someone else has written after it in its thread
//! or its channel, it's dropped instead.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::http::MessageDto;

fn is_false(b: &bool) -> bool {
    !b
}

/// Body of `PUT .../reminder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetReminderRequest {
    /// When: ahead of now, at most a year.
    #[serde(with = "time::serde::rfc3339")]
    pub remind_at: OffsetDateTime,
    /// Remind only if nobody else has written after the message by then, in its thread
    /// or its channel. Only for your own messages (`invalid_request` otherwise).
    #[serde(default, skip_serializing_if = "is_false")]
    pub only_if_no_reply: bool,
}

/// A reminder of yours, with its message as you can read it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderDto {
    pub message: MessageDto,
    #[serde(with = "time::serde::rfc3339")]
    pub remind_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "is_false")]
    pub only_if_no_reply: bool,
    /// When it came due; `None` while it waits. A due one stays until cleared.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub due_since: Option<OffsetDateTime>,
}

/// `GET /v1/reminders`: due ones first (the latest first), then waiting ones (the
/// soonest first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemindersResponse {
    pub reminders: Vec<ReminderDto>,
}
