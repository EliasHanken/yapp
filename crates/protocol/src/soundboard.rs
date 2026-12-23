//! The soundboard (`soundboard.v1`, docs/plans/2026-12-22-soundboard.md): short sounds that
//! belong to a workspace, played in its voice rooms. No audio is sent when one is played:
//! the server says who played what, and each app plays its own copy, as loud as its person
//! wants it, or not at all.
//!
//! - `GET /v1/workspaces/{id}/sounds` ([`SoundListResponse`]) and `GET /v1/sounds/{id}` (the
//!   file: one mono Ogg Opus stream): the workspace's members, whether it's on or off.
//! - `POST /v1/workspaces/{id}/sounds?name=...&emoji=...`, the file as the body: whoever may
//!   add emoji. The server reads the file itself, works out the length, and refuses anything
//!   that isn't one such stream of at most [`LONGEST`] with `invalid_request`, and more than
//!   [`MAX_BYTES`] with `payload_too_large`. Answers the new [`SoundDto`].
//! - `PATCH /v1/workspaces/{id}/sounds/{sound_id}` ([`EditSoundRequest`]): whoever may add
//!   emoji, for their own sounds and those of people below them; whoever manages the
//!   workspace, for any. Answers the [`SoundDto`] as it is now.
//! - `DELETE /v1/workspaces/{id}/sounds/{sound_id}`: the same people.
//! - `PUT /v1/workspaces/{id}/soundboard` ([`SetSoundboardRequest`]): whoever manages the
//!   workspace. What
//!   holds now is in [`WorkspaceDto::soundboard`](crate::http::WorkspaceDto::soundboard).
//! - `POST /v1/voice/sound` ([`PlaySoundRequest`]): from the device in the call, for a sound
//!   of that room's workspace, by someone who may speak there; muting only yourself doesn't
//!   stop you. `204`, and `voice.sound` goes to everyone in the call, you included, except
//!   between two people with a block. `rate_limited` says how long until the next.
//!
//! `sounds.changed` says to read the list again: an app stops a sound that isn't on it any
//! more, and drops its copy.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use yapp_domain::{ReactionEmoji, SoundId, SoundName, UserId, WorkspaceId};

/// The longest a sound plays.
pub const LONGEST: Duration = Duration::from_secs(5);
/// The largest one: [`LONGEST`] at 64 kbit/s is 40 KB, and an encoder may go over its rate
/// for a sound this short.
pub const MAX_BYTES: u64 = 64 * 1024;

/// One person plays one sound in this time, unless the server's operator says otherwise:
/// for an app to say when the next one can be played. The server decides.
pub const ONE_EVERY: Duration = Duration::from_secs(10);

/// One of a workspace's sounds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundDto {
    pub id: SoundId,
    pub workspace_id: WorkspaceId,
    pub name: SoundName,
    /// One standard emoji, to find it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<ReactionEmoji>,
    /// How long it plays, worked out by the server from the file.
    pub duration_ms: u32,
    /// Who added it; still them, as "Deleted account", once their account is deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<UserId>,
}

/// `GET /v1/workspaces/{id}/sounds`, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundListResponse {
    pub sounds: Vec<SoundDto>,
}

/// `PATCH /v1/workspaces/{id}/sounds/{sound_id}`: its name and emoji from now on. Without
/// `emoji` it has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditSoundRequest {
    pub name: SoundName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<ReactionEmoji>,
}

/// `PUT /v1/workspaces/{id}/soundboard`: whether sounds can be played in the workspace's
/// voice rooms. Its sounds stay either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSoundboardRequest {
    pub enabled: bool,
}

/// `POST /v1/voice/sound`: play it to the call this device is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaySoundRequest {
    pub sound_id: SoundId,
}
