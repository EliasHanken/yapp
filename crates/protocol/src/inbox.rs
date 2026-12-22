//! Activity (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md): the messages that need
//! you, for you alone, the same on every device.
//!
//! - What needs you, newest first: `GET /v1/inbox[?before=<cursor>]` ([`InboxResponse`],
//!   [`MAX_INBOX_PAGE`] a page).
//!
//! The server puts a message here when it's written: one that mentions you or quotes a
//! message of yours, in a channel or a group conversation you can read. Nothing for your
//! own messages, nor in one-to-one conversations, whose unread mark already says it.
//! Message and friend requests, due reminders, threads, unread conversations and reports
//! have lists of their own; an app shows them beside these.
//!
//! A message shows here only while you can read it: not once it's deleted, nor after you
//! lose its channel, nor while you block its author. Getting the channel back, or
//! unblocking, shows it again.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::http::MessageDto;

/// Items in one page of `GET /v1/inbox`.
pub const MAX_INBOX_PAGE: usize = 100;

/// Why a message needs you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxKind {
    /// It names you.
    Mention,
    /// It quotes a message of yours (and may name you too).
    Reply,
    /// A reason a newer server knows: leave the item out.
    #[serde(other)]
    Unknown,
}

/// A message that needs you.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItemDto {
    /// As you can read it now. A silent one ([`MessageDto::silent`]) is listed but not
    /// for counting.
    pub message: MessageDto,
    pub kind: InboxKind,
    /// When it came to need you: the message's time, or the edit's that named you.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    /// Whether you had read up to it, in its channel or its thread, when this was
    /// answered. Reading it here or on another device doesn't change the list, so
    /// `inbox.changed` doesn't tell of it: `read.updated` and `thread.state` do.
    pub seen: bool,
}

/// `GET /v1/inbox`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxResponse {
    pub items: Vec<InboxItemDto>,
    /// `before` for the next page; `None` on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}
