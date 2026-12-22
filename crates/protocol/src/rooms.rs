//! Temporary voice rooms (`rooms.v1`, docs/plans/2026-12-22-temporary-rooms.md): a voice
//! channel any member may make, which goes away by itself.
//!
//! - `POST /v1/workspaces/{id}/rooms` ([`StartRoomRequest`]) answers the channel
//!   ([`StartRoomResponse`]): a new room, or the one you have open there already.
//!   `conflict` if yours is open and you ask for a private one, or the other way round,
//!   or if the workspace has as many open as it may; `forbidden` where you may not make
//!   one; `rate_limited` with the limit `rooms`.
//! - `PUT /v1/rooms/{channel}/name` ([`crate::http::RenameChannelRequest`]) and
//!   `DELETE /v1/rooms/{channel}`: `204`; its maker, and moderators and up (renaming:
//!   those who manage channels). Any name will do, one that a channel or another room has
//!   too: refusing it would tell of private ones.
//! - `GET`/`PUT /v1/workspaces/{id}/room-settings` ([`RoomSettingsDto`]): those who manage
//!   the workspace's settings.
//!
//! A room is a channel in every other way: joining, messages and members go through a
//! channel's routes. [`crate::http::ChannelDto::room`] marks one, and
//! [`crate::http::WorkspaceDto::may_start_rooms`] says whether you may make one.
//!
//! It ends, with its messages and files, once nobody has been in voice in it for
//! [`EMPTY_FOR_MINUTES`]. Apps hear of that as of any change to what they can see:
//! `directory.changed`.

use serde::{Deserialize, Serialize};
use yapp_domain::{RoomMakers, UserId};

use crate::http::ChannelDto;

/// How long a room stays with nobody in voice in it, in minutes.
pub const EMPTY_FOR_MINUTES: u32 = 3;
/// Rooms open at once in a workspace until its admins choose another number.
pub const DEFAULT_MAX_OPEN: u32 = 10;
/// The most rooms a workspace may allow at once.
pub const MAX_MAX_OPEN: u32 = 50;

/// What the audit log says instead of a private room's name, which is only for those in it
/// ([`crate::http::AuditAction::RoomEnded`]). No room is called this: names have no spaces.
pub const A_PRIVATE_ROOM: &str = "a private room";

/// What makes a channel a temporary room ([`ChannelDto::room`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomDto {
    /// Who made it; missing if their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<UserId>,
}

/// Body of `POST /v1/workspaces/{id}/rooms`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRoomRequest {
    /// Only people added to it see it. It can't change later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRoomResponse {
    pub channel: ChannelDto,
}

/// `GET /v1/workspaces/{id}/room-settings`: who may make rooms there, and how many may
/// be open at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSettingsDto {
    pub who: RoomMakers,
    pub max_open: u32,
}

/// Body of `PUT /v1/workspaces/{id}/room-settings`; answered with [`RoomSettingsDto`].
/// `max_open` is 1 to [`MAX_MAX_OPEN`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRoomSettingsRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub who: RoomMakers,
    pub max_open: u32,
}
