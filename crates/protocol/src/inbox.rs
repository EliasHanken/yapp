//! Activity (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md): the messages that need
//! you, for you alone, the same on every device.
//!
//! - What needs you, newest first: `GET /v1/inbox[?before=<cursor>]` ([`InboxResponse`],
//!   [`MAX_INBOX_PAGE`] a page).
//! - What you finished, the last finished first: the same with `done=true`.
//! - Finish items, or put them back: `PUT /v1/inbox/done` ([`SetInboxDoneRequest`],
//!   answered `204`). Several at once: it counts as one of your small changes, so an app
//!   gathers what's finished quickly after each other.
//!
//! Your devices hear of every change as `inbox.changed`, which says nothing more, and read
//! the list again. So should an app after connecting, and after `directory.changed`, as
//! what you can read changed.
//!
//! The server puts a message here when it's written: one that mentions you or quotes a
//! message of yours, in a channel or a group conversation you can read. Nothing for your
//! own messages, nor in one-to-one conversations, whose unread mark already says it.
//! Message and friend requests, due reminders, threads, unread conversations and reports
//! have lists of their own; an app shows them beside these.
//!
//! A message shows here only while you can read it: not once it's deleted, nor after you
//! lose its channel, nor while you block its author. What became of an event you had
//! answered (`events.v1`) shows also once its message is deleted, and whoever made it. Getting the channel back, or
//! unblocking, shows it again.
//!
//! Answering finishes an item too: a message of yours that quotes it, or one in its
//! thread, up to what you had seen there
//! ([`PostMessageRequest::thread_read_seq`](crate::http::PostMessageRequest::thread_read_seq)).
//! One the server sends for you later (scheduled, or released by a moderator) finishes
//! only what it quotes. A reaction finishes nothing. In time the server finishes old ones
//! itself, the oldest first, and forgets those finished long ago; how long isn't part of
//! the protocol.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::MessageId;

use crate::http::MessageDto;

/// Items in one page of `GET /v1/inbox`.
pub const MAX_INBOX_PAGE: usize = 100;
/// Messages one `PUT /v1/inbox/done` names at most.
pub const MAX_INBOX_DONE: usize = 100;

/// Why a message needs you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxKind {
    /// It names you.
    Mention,
    /// It quotes a message of yours (and may name you too).
    Reply,
    /// An event you had said Interested or Going to has a new time
    /// ([`InboxItemDto::event_at`]); its message shows it. This and the two below only to
    /// apps with `events.v1`.
    EventMoved,
    /// Such an event was cancelled.
    EventCancelled,
    /// Such an event's message was deleted, and the event with it. The message is empty,
    /// and nothing here says what it was called: that may be why it's gone.
    EventRemoved,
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
    /// About an event: when it starts now, or would have.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub event_at: Option<OffsetDateTime>,
    /// Whether you had read up to it, in its channel or its thread, when this was
    /// answered. Reading it here or on another device doesn't change the list, so
    /// `inbox.changed` doesn't tell of it: `read.updated` and `thread.state` do.
    pub seen: bool,
    /// When it was finished; `None` while it needs you.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub done_at: Option<OffsetDateTime>,
}

/// `GET /v1/inbox`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxResponse {
    pub items: Vec<InboxItemDto>,
    /// `before` for the next page; `None` on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// The messages you finished lately, the last first: what an app shows as needing you
    /// by its own reading (a red @ on a channel) and shouldn't any more. Only on the first
    /// page of what needs you.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub done: Vec<MessageId>,
}

/// Body of `PUT /v1/inbox/done`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetInboxDoneRequest {
    /// At most [`MAX_INBOX_DONE`]. One that isn't in your list (any more) is passed over,
    /// so a change made offline can always be sent.
    pub message_ids: Vec<MessageId>,
    /// `true` finishes them, `false` puts them back.
    pub done: bool,
}
