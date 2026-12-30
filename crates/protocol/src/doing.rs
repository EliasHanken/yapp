//! What someone is doing right now, such as "Playing Hades II" (`doing.v1`,
//! docs/plans/2026-12-30-playing.md). YAPP's own games in a call are something else:
//! [`crate::game_seats`].
//!
//! - `PUT /v1/account/doing` ([`SetDoingRequest`]): what this device's person does, or that
//!   it's over. `204`, also when it goes to nobody: while they're on Do Not Disturb or
//!   Invisible, or the device isn't connected, the server keeps nothing. Saying something
//!   counts against the limit `presence`; that it's over is always taken. A refused one ends
//!   what the device said before.
//! - `friend.doing` ([`FriendDoing`]): to that person's friends only, on connections that
//!   named `doing.v1`: when it changes, and as a device connects for each friend who does
//!   something. Everyone does nothing until it says otherwise.
//!
//! The server holds it in memory for each device, until that device says it's over,
//! disconnects or signs out, or its person chooses Do Not Disturb or Invisible. A device
//! that connects starts with nothing, and says it again. With two devices, the one that said
//! something new last counts.
//!
//! An app says something only to a server that lists `doing.v1`.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, de::Error};
use yapp_domain::{Known, UserId};

/// What kind of thing it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoingKind {
    /// Playing the game with this name.
    Playing,
    /// A kind a newer app knows: shown as nothing. Never sent or accepted.
    #[serde(other)]
    Unknown,
}

impl Known for DoingKind {
    fn is_known(&self) -> bool {
        *self != DoingKind::Unknown
    }
}

/// What someone is doing. Its `Debug` leaves the name out: it's for that person's friends,
/// and never for a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoingDto {
    pub kind: DoingKind,
    /// By the rules of [`yapp_domain::DoingName`], which whoever reads it checks again. A
    /// kind that a newer server knows may have none.
    #[serde(default)]
    pub name: String,
}

impl fmt::Debug for DoingDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DoingDto")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// `PUT /v1/account/doing`: what you do, or nothing (`null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetDoingRequest {
    #[serde(deserialize_with = "known")]
    pub doing: Option<DoingDto>,
}

/// As [`crate::strict::known`], for one that may be `null`.
fn known<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DoingDto>, D::Error> {
    match Option::<DoingDto>::deserialize(d)? {
        Some(doing) if !doing.kind.is_known() => {
            Err(D::Error::custom("a value this server doesn't know"))
        }
        doing => Ok(doing),
    }
}

/// What your friend `user_id` does now; left out when it's over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendDoing {
    pub user_id: UserId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<DoingDto>,
}
