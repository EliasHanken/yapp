//! Side talk (feature `voice.aside.v1`, docs/plans/2026-12-22-side-talk.md): in a call,
//! talking to a few people in it without the others hearing. Everyone who sees who is in the
//! call sees that someone does, and to whom. What is said never comes here: the speaker's
//! app sends it as a second microphone track, which the call's media server hands only to
//! those the app lists there.
//!
//! - `PUT /v1/voice/aside` ([`AsideRequest`]): from the device in the call, the one to
//!   [`MAX_ASIDE`] people you talk aside to from now on, in place of any before. Publish no
//!   second microphone track before it's answered. `aside_unreachable` if one of them
//!   can't be reached: they aren't in this call, their app doesn't know side talk, they
//!   turned it off, or one of you blocked the other. The answer doesn't say why; it says
//!   who (`user_id`) if they're in the call. What you had chosen before stands.
//! - `DELETE /v1/voice/aside`: you're done, talking or not. Fine if you had chosen nobody.
//! - `PUT /v1/voice/aside/talking` ([`AsideTalkingRequest`]): you began or stopped talking
//!   to them. `not_found` if you have chosen nobody, `conflict` while you're deafened.
//!   Stopping is never refused.
//! - `GET` and `PUT /v1/account/aside-settings` ([`AsideSettingsDto`]): whether others may
//!   talk aside to you, on all your devices. Turned off, it ends for you at once.
//!
//! The app sends these one at a time, each when the last is answered. If two cross all the
//! same, the one that reached the server later decides, and the older one changes nothing
//! once it has: choosing and beginning to talk are then answered `conflict`, being done and
//! stopping as ever. When they arrive is all that the server can go by; two that the network
//! turned around are taken in the wrong order. One from before you sat down, or before your
//! device came back, counts as older too.
//!
//! Who talks aside to whom is in their voice state ([`AsideDto`]), and nowhere else: when
//! the state no longer has it, it's over, and when someone is gone from it, they must hear
//! nothing more. It changes without being asked when one of those chosen leaves the call,
//! turns side talk off, comes back with an app that doesn't know it, or a block is made. It
//! ends when the speaker may no longer speak, sits down anew or in another room, or their
//! device comes back after its connection to the server was gone, and when the server
//! restarts: an app that goes on asks again.
//!
//! An app plays a second microphone track only while the speaker's state names its own
//! person. The server takes someone out of the call who goes on publishing one that their
//! state doesn't account for.

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

/// How many people someone talks aside to at most.
pub const MAX_ASIDE: usize = 4;

/// Body of `PUT /v1/voice/aside`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsideRequest {
    /// One to [`MAX_ASIDE`] others in your call.
    pub to: Vec<UserId>,
}

/// Body of `PUT /v1/voice/aside/talking`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsideTalkingRequest {
    pub on: bool,
}

/// `GET /v1/account/aside-settings`: whether others may talk aside to you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsideSettingsDto {
    pub reachable: bool,
}

/// Body of `PUT /v1/account/aside-settings`; answered with [`AsideSettingsDto`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAsideSettingsRequest {
    pub reachable: bool,
}

/// Someone in a call has chosen people to talk aside to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsideDto {
    pub to: AsideTo,
    /// They're talking to them now, as their app said; left out when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub talking: bool,
}

/// Those someone talks aside to: at most [`MAX_ASIDE`], each once, in order of their ids.
/// On the wire a list. A longer one, from a newer server, is cut: whoever isn't in it
/// hears nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<UserId>", into = "Vec<UserId>")]
pub struct AsideTo([Option<UserId>; MAX_ASIDE]);

impl AsideTo {
    pub fn people(&self) -> impl Iterator<Item = UserId> + '_ {
        self.0.iter().flatten().copied()
    }

    pub fn has(&self, user: UserId) -> bool {
        self.0.contains(&Some(user))
    }

    pub fn is_empty(&self) -> bool {
        self.people().next().is_none()
    }
}

impl FromIterator<UserId> for AsideTo {
    fn from_iter<I: IntoIterator<Item = UserId>>(people: I) -> Self {
        let once: std::collections::BTreeSet<UserId> = people.into_iter().collect();
        let mut to = AsideTo::default();
        for (place, user) in to.0.iter_mut().zip(once) {
            *place = Some(user);
        }
        to
    }
}

impl From<Vec<UserId>> for AsideTo {
    fn from(people: Vec<UserId>) -> Self {
        people.into_iter().collect()
    }
}

impl From<AsideTo> for Vec<UserId> {
    fn from(to: AsideTo) -> Self {
        to.people().collect()
    }
}
