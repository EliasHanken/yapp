//! Reactions thrown at a spot in a call (`voice.react.v1`,
//! docs/plans/2026-12-25-call-stage.md section 8): an emoji somewhere on someone's tile or on
//! the screen they share, which everyone in the call sees there for a moment. Nothing of it is
//! kept.
//!
//! - `POST /v1/voice/reaction` ([`ThrowReactionRequest`]), from the device in the call.
//!   `204`, and [`ReactionThrownDto`] goes to everyone in the call as `voice.reaction`, you
//!   included, except between two people with a block. If whoever it's thrown at and you have a
//!   block between you, only you are told. `403` if you may not speak there now, `404` if you or
//!   they aren't in the call, or they don't share that screen. At most [`MOST`] each [`EVERY`].
//!
//! It goes through the server, not over the call's data channel: the server holds everyone to
//! the limit and to who may be heard, and it's there in a direct call too.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, ReactionEmoji, UserId};

/// How many one person may throw each [`EVERY`].
pub const MOST: usize = 5;
pub const EVERY: Duration = Duration::from_secs(1);

/// The far edge of a picture, from its left or top at 0 ([`Spot`]).
pub const FAR: u16 = 10_000;

/// A place in a picture, as shares of its width and height, so it's the same place however
/// large it's drawn and whatever is cut off it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spot {
    /// Ten-thousandths of the width, from the left; at most [`FAR`].
    pub x: u16,
    /// Of the height, from the top.
    pub y: u16,
}

impl Spot {
    pub const MIDDLE: Spot = Spot {
        x: FAR / 2,
        y: FAR / 2,
    };

    /// It's in the picture.
    pub fn is_in(self) -> bool {
        self.x <= FAR && self.y <= FAR
    }
}

/// What of someone's it's thrown at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThrownAt {
    /// Their tile: their camera's picture, or their face.
    Person,
    /// The screen they share.
    Screen,
    /// The one they share beside the first (`share.second.v1`).
    SecondScreen,
    /// Something a newer app has.
    #[serde(other)]
    Unknown,
}

/// `POST /v1/voice/reaction`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThrowReactionRequest {
    pub user_id: UserId,
    pub at: ThrownAt,
    pub spot: Spot,
    /// A standard emoji: a workspace's own aren't thrown.
    pub emoji: ReactionEmoji,
}

/// Someone in your call threw one: the `voice.reaction` frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionThrownDto {
    pub channel_id: ChannelId,
    pub by: UserId,
    /// At whom.
    pub user_id: UserId,
    pub at: ThrownAt,
    pub spot: Spot,
    pub emoji: ReactionEmoji,
}
