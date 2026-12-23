//! Keeping someone out of one channel (feature `channel.bans.v1`,
//! docs/plans/2026-12-22-roles-and-permissions.md, slice 5).
//!
//! - `PUT /v1/channels/{id}/bans/{user}` ([`KeepOutRequest`]): `204`; those who may keep
//!   people out of channels, on someone below them, in a channel they can read. Asked
//!   again, it replaces how long and why.
//! - `DELETE /v1/channels/{id}/bans/{user}`: `204`, also when nothing keeps them out.
//! - `GET /v1/channels/{id}/bans` ([`ChannelBansResponse`]): for those same people.
//!
//! Someone kept out can't tell the channel from one that isn't there: reading, posting,
//! searching, joining its call and every other route answer as for an unknown channel. It
//! holds however they'd get in (a public channel, having been added, rejoining), and ends
//! by itself if a time was given. What they wrote stays. Conversations have none.
//!
//! The person's own app learns that, where and until when
//! ([`WorkspaceDto::kept_out`](crate::http::WorkspaceDto::kept_out)), never who or why.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::ChannelId;

use crate::http::UserDto;

/// The shortest time someone is kept out for, in minutes, when one is given.
pub const KEEP_OUT_MIN_MINUTES: u32 = 5;
/// The longest, in minutes: 30 days. For longer, give none: until it's lifted.
pub const KEEP_OUT_MAX_MINUTES: u32 = 30 * 24 * 60;
/// Longest reason, in characters.
pub const MAX_KEEP_OUT_REASON_CHARS: usize = 200;

/// Body of `PUT /v1/channels/{id}/bans/{user}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepOutRequest {
    /// [`KEEP_OUT_MIN_MINUTES`] to [`KEEP_OUT_MAX_MINUTES`] from now; left out, until
    /// someone lifts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// For the others who may lift it; at most [`MAX_KEEP_OUT_REASON_CHARS`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Answer of `GET /v1/channels/{id}/bans`, the latest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelBansResponse {
    pub bans: Vec<ChannelBanDto>,
}

/// Someone kept out of a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelBanDto {
    pub user: UserDto,
    /// Who keeps them out; missing if their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banned_by: Option<UserDto>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// When it ends by itself; missing if it lasts until lifted.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub until: Option<OffsetDateTime>,
}

/// A channel someone keeps you out of, as your own app is told. Its name isn't here: it
/// may have changed since you could see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptOutDto {
    pub channel_id: ChannelId,
    /// When you can read it again; missing if it lasts until lifted.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub until: Option<OffsetDateTime>,
}
