//! Forwarding a message (`forward.v1`, beta slice 9): a copy of its text, GIF and
//! stickers, posted by you where you can post, marked as forwarded. The mark names the
//! channel it came from only when everyone who can read the copy can read that channel
//! too (or would, were they not kept out of it); it never carries a link, an id or who wrote the original.

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, ClientMessageId, MessageId};

/// Body of `POST /v1/channels/{id}/forwards`: forward `message`, in `channel_id`, to the
/// channel in the path. Needs read access there and post access here; either missing is
/// `not_found`. A message with files other than stickers, a poll or a call record can't
/// be forwarded (`invalid_request`). Idempotent on `(author, client_message_id)`; the
/// answer is the new message, as for posting one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForwardRequest {
    pub client_message_id: ClientMessageId,
    pub channel_id: ChannelId,
    pub message_id: MessageId,
}

/// On a forwarded copy ([`crate::http::MessageDto::forwarded`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardedDto {
    /// The name of the channel it came from, as when it was forwarded: given only if
    /// everyone who could read the copy then could read that channel too, or knew of it
    /// as someone kept out of it. Never for a
    /// conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}
