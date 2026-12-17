//! Sending later and sending silently (#165).
//!
//! - Schedule a message with `POST /v1/channels/{id}/scheduled`
//!   ([`ScheduleMessageRequest`], answered with [`ScheduledMessageDto`]). It's yours
//!   alone until its time: nobody else can see it or learn of it.
//! - Your waiting messages, in every channel, soonest first: `GET /v1/scheduled`
//!   ([`ScheduledListResponse`]).
//! - Change one with `PATCH /v1/scheduled/{id}` ([`EditScheduledRequest`]), or remove it
//!   with `DELETE /v1/scheduled/{id}`, until it's sent: after that both answer
//!   `not_found`.
//!
//! At its time the server posts it as you, checking the read and post rules again. If
//! they no longer allow it, it isn't sent: it stays in your list with
//! [`ScheduledMessageDto::failed`] saying why, until you remove it. Your devices hear of
//! every change as `scheduled.changed`, with the whole list.
//!
//! A message sent silently ([`PostMessageRequest::silent`](crate::http::PostMessageRequest::silent),
//! or a silent scheduled one) carries [`MessageDto::silent`](crate::http::MessageDto::silent):
//! apps don't ping or count it as a mention, but it's still unread.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, ScheduledMessageId};

fn is_false(b: &bool) -> bool {
    !b
}

/// A message to send later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleMessageRequest {
    /// Becomes the message's own key when it's sent (ADR-0004); scheduling twice with
    /// the same key answers the first.
    pub client_message_id: ClientMessageId,
    /// Text only: files and GIFs are sent at once.
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<MessageId>,
    /// Send it without notifying anyone.
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
    /// When it goes out: ahead of now, at most a year.
    #[serde(with = "time::serde::rfc3339")]
    pub send_at: OffsetDateTime,
}

/// A message of yours waiting to go out, or that couldn't be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMessageDto {
    pub id: ScheduledMessageId,
    pub channel_id: ChannelId,
    pub client_message_id: ClientMessageId,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<MessageId>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub send_at: OffsetDateTime,
    /// Why it wasn't sent at its time, said for people: then it waits here until you
    /// remove it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// `GET /v1/scheduled`, and the `scheduled.changed` frame: your scheduled messages,
/// soonest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledListResponse {
    pub messages: Vec<ScheduledMessageDto>,
}

/// `PATCH /v1/scheduled/{id}`: what to change; what's left out stays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditScheduledRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub send_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silent: Option<bool>,
}
