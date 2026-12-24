//! Hosting voice (feature `voice.host.v1`): moving people between a workspace's voice
//! rooms, disconnecting them, and muting them for everyone.
//!
//! - `POST /v1/channels/{from}/voice/move` ([`MovePeopleRequest`], [`MovePeopleResponse`]):
//!   moderators and up, or everyone where the workspace says so
//!   ([`VoiceSettingsRequest`]). You need to be able to join both rooms, and so does each
//!   person; people keep being muted or deafened, and stop sharing and showing a camera.
//! - `DELETE /v1/channels/{id}/voice/{user_id}`: moderators and up. They may come back.
//! - `PUT` ([`VoiceMuteRequest`]) and `DELETE /v1/workspaces/{id}/voice-mutes/{user_id}`:
//!   moderators and up. It stops their microphone only, in every voice room of the
//!   workspace, until it ends or is lifted, also if they leave and come back.
//!
//! None of it works on someone above you ([`yapp_domain::Role::reaches_in_voice`]).
//!
//! The person's own app is told: `voice.moved` before its `voice.seat` changes, so it
//! can say who moved it and offer the way back before it opens a microphone in the new
//! room; `voice.disconnected` before its seat goes; and `voice.rights` whenever what it
//! may send there changes. An app without the feature would follow a move without a
//! word, so nobody is moved on one ([`MoveOutcome::AppTooOld`]).

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

/// People one request may move: a full room.
pub const MAX_MOVED_AT_ONCE: usize = 25;

/// How long a mute may last, in minutes: a quarter of an hour, an hour or a day.
pub const VOICE_MUTE_MINUTES: [u32; 3] = [15, 60, 24 * 60];

/// `POST /v1/channels/{from}/voice/move`: move `user_ids`, who are in `from`, to `to`,
/// another voice room of the same workspace. Yourself too, if you're there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovePeopleRequest {
    pub to: yapp_domain::ChannelId,
    /// 1 to [`MAX_MOVED_AT_ONCE`].
    pub user_ids: Vec<UserId>,
}

/// What became of each person asked for, in the order asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovePeopleResponse {
    pub people: Vec<MovedDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedDto {
    pub user_id: UserId,
    pub outcome: MoveOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveOutcome {
    Moved,
    /// They aren't in the room they were to be moved from. It says no more: not whether
    /// they're in another room or in a call.
    NotThere,
    /// They can't join the room.
    CannotJoin,
    RoomFull,
    /// They're above you in the workspace.
    AboveYou,
    /// Their device is losing its connection just now.
    Reconnecting,
    /// Their app couldn't tell them, so it isn't moved.
    AppTooOld,
    /// Other members moved them a few times in the last minute already. Moderators and up
    /// aren't held by it.
    TooOften,
    /// An outcome a newer server knows: they weren't moved.
    #[serde(other)]
    Unknown,
}

/// `PUT /v1/workspaces/{id}/voice-mutes/{user_id}`: mute them for everyone, or change
/// how long for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceMuteRequest {
    /// One of [`VOICE_MUTE_MINUTES`], from now.
    pub minutes: u32,
}

/// `PUT /v1/workspaces/{id}/voice-settings`: owner and admins. What holds now is in
/// [`crate::http::WorkspaceDto::everyone_moves`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceSettingsRequest {
    /// Every member may move people (nobody above them), not only moderators and up.
    pub everyone_moves: bool,
}

/// Why you may send less than usual in a call (`voice.rights`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldBackBy {
    /// You're timed out in the workspace.
    TimeOut,
    /// You were muted for everyone.
    Mute,
    /// You joined just before a lockdown.
    Lockdown,
    /// You haven't agreed to the workspace's rules.
    Rules,
    /// Only some roles may send all there is in this room (`channel.access.v1`).
    Limited,
    /// A reason a newer server knows.
    #[serde(other)]
    Unknown,
}
