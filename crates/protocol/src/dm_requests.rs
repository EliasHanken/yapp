//! DM safety (`dm_requests.v1`, docs/plans/2026-12-20-dm-safety.md): who can message
//! you, and message requests.
//!
//! - Your choice: `GET /v1/account/dm-settings` ([`DmSettingsDto`]) and `PUT` with the
//!   same body. It decides only conversations started from then on.
//! - A new conversation from someone you don't already talk to, while you ask first,
//!   waits on you: it isn't in your conversations, and none of its events reach you.
//!   Those with a message are your requests, newest first: `GET /v1/dms/requests`
//!   ([`DmRequestsResponse`]). You may read one's history (`GET
//!   /v1/channels/{id}/messages`) to decide, but not write, react, type or join its call.
//! - `POST /v1/dms/{id}/accept` makes it one of your conversations (your devices are
//!   told to refetch them); `POST /v1/dms/{id}/ignore` drops it from your requests for
//!   good. Both answer `404` for anything that isn't a request waiting on you.
//! - Your devices hear of every change to your requests as `dm_requests.changed`.
//!
//! Whoever wrote is never told whether you accepted, ignored or haven't looked, except
//! when you take messages only from people you already talk to: then starting a
//! conversation with you is refused at once (`dm_closed`).
//!
//! Friends (`friends.v1`) always come in, whatever you chose. `friends` lets in only
//! friends and people you already talk to, and refuses anyone else at once (`dm_closed`,
//! with its own sentence). An app without it reads that choice as `unknown`.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, DmFrom, Seq, UserId};

use crate::http::UserDto;

/// `GET /v1/account/dm-settings`: who can message you.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmSettingsDto {
    pub from: DmFrom,
}

/// Body of `PUT /v1/account/dm-settings`; answered with [`DmSettingsDto`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDmSettingsRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub from: DmFrom,
}

/// A conversation waiting on you, with its newest message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmRequestDto {
    pub id: ChannelId,
    /// Everyone in it, you included.
    pub members: Vec<UserDto>,
    pub latest_seq: Seq,
    pub latest: DmRequestPreviewDto,
}

/// A request's newest message, as a line to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmRequestPreviewDto {
    pub author_id: UserId,
    /// Its first line, shortened; empty for a message of only files (see
    /// `attachments`) or a call.
    pub text: String,
    /// How many files it carries; left out when none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: u32,
    #[serde(with = "time::serde::rfc3339")]
    pub sent_at: OffsetDateTime,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// `GET /v1/dms/requests`: the conversations waiting on you that have a message, the
/// newest message first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmRequestsResponse {
    pub requests: Vec<DmRequestDto>,
}
