//! How loud each person is for you, and who you've muted for yourself. Nobody else is
//! told, them included. Kept for the account on this device, so it holds in every room
//! and after a restart; signing out deletes it with the rest of the cache. Playing it is
//! the engine's ([`super::Call::set_person_volume`]).
//!
//! It's about their voice. The sound of something they share isn't part of it.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// The preference that keeps them all.
const PREF: &str = "voice.person_volumes";

/// How loud someone's voice is for you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Kept", into = "Kept")]
pub struct PersonVolume {
    percent: u8,
    muted: bool,
}

/// It as kept.
#[derive(Serialize, Deserialize)]
struct Kept {
    percent: u8,
    #[serde(default)]
    muted: bool,
}

impl From<Kept> for PersonVolume {
    fn from(kept: Kept) -> Self {
        PersonVolume {
            muted: kept.muted,
            ..PersonVolume::new(kept.percent)
        }
    }
}

impl From<PersonVolume> for Kept {
    fn from(volume: PersonVolume) -> Self {
        Kept {
            percent: volume.percent,
            muted: volume.muted,
        }
    }
}

/// As loud as everyone else.
impl Default for PersonVolume {
    fn default() -> Self {
        PersonVolume::new(Self::USUAL)
    }
}

impl PersonVolume {
    /// In percent: as loud as without a choice of yours.
    pub const USUAL: u8 = 100;
    /// In percent: twice that.
    pub const MOST: u8 = 200;

    /// `percent` of the usual, [`Self::MOST`] at most; not muted.
    pub fn new(percent: u8) -> Self {
        PersonVolume {
            percent: percent.min(Self::MOST),
            muted: false,
        }
    }

    /// As loud as this, but muted, or not any more: then it's as loud as it was.
    pub fn muted(self, muted: bool) -> Self {
        PersonVolume { muted, ..self }
    }

    /// How loud they are while not muted, in percent of the usual.
    pub fn percent(self) -> u8 {
        self.percent
    }

    /// You muted them for yourself.
    pub fn is_muted(self) -> bool {
        self.muted
    }

    /// Nothing of them is heard: muted, or turned all the way down.
    pub fn is_silent(self) -> bool {
        self.muted || self.percent == 0
    }
}

/// Everyone who isn't as loud as usual.
pub(crate) type PersonVolumes = Arc<BTreeMap<UserId, PersonVolume>>;

impl ClientHandle {
    /// How loud `user` is for you, in every call on this device.
    pub fn person_volume(&self, user: UserId) -> PersonVolume {
        chosen(&self.shared).get(&user).copied().unwrap_or_default()
    }

    /// Hear `user` at `volume`: kept on this device, told to nobody, and applied at once
    /// to a call that is up. Nothing to set for yourself.
    /// [`ClientEvent::PersonVolumesChanged`] follows.
    pub fn set_person_volume(&self, user: UserId, volume: PersonVolume) {
        let sh = &self.shared;
        if user == sh.user.id || self.person_volume(user) == volume {
            return;
        }
        let all = sh.calls.set_person_volume(user, volume);
        let kept = serde_json::to_string(&*all).map_err(|e| e.to_string());
        let kept =
            kept.and_then(|json| sh.cache.queue_pref(PREF, &json).map_err(|e| e.to_string()));
        if let Err(error) = kept {
            tracing::warn!(error, "couldn't keep how loud someone is");
        }
        // A call that is up applies it when it hears this.
        let _ = sh.events.send(ClientEvent::PersonVolumesChanged);
    }
}

/// Your choices, as set this run or kept from an earlier one.
pub(crate) fn chosen(sh: &Shared) -> PersonVolumes {
    if let Some(volumes) = sh.calls.person_volumes() {
        return volumes;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    let volumes = stored.and_then(|json| serde_json::from_str(&json).ok());
    sh.calls
        .remember_person_volumes(Arc::new(volumes.unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muting_keeps_the_volume_for_later_and_silence_is_either() {
        let quiet = PersonVolume::new(40);
        assert!(quiet.muted(true).is_silent());
        assert_eq!(quiet.muted(true).percent(), 40);
        assert_eq!(quiet.muted(true).muted(false), quiet);
        assert!(PersonVolume::new(0).is_silent());
        assert!(!PersonVolume::new(0).is_muted());
        assert!(!PersonVolume::default().is_silent());
    }

    #[test]
    fn what_was_kept_never_plays_louder_than_the_most() {
        let read = |json: &str| serde_json::from_str::<PersonVolume>(json).unwrap();
        assert_eq!(read(r#"{"percent":255}"#), PersonVolume::new(200));
        let muted = PersonVolume::new(80).muted(true);
        assert_eq!(read(&serde_json::to_string(&muted).unwrap()), muted);
    }
}
