//! How loud each person is for you, and who you've muted for yourself. Nobody else is
//! told, them included. Kept for the account on this device, so it holds in every room
//! and after a restart; signing out deletes it with the rest of the cache. Playing it is
//! the engine's ([`super::Call::set_person_volume`]).
//!
//! Someone you've blocked is muted for you until you choose otherwise. That's only for
//! you as well: they aren't told, and they still hear you.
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
    /// Wider than ours: a newer app may go further, which is the most here.
    percent: u64,
    #[serde(default)]
    muted: bool,
}

impl From<Kept> for PersonVolume {
    fn from(kept: Kept) -> Self {
        PersonVolume {
            muted: kept.muted,
            ..PersonVolume::new(kept.percent.min(Self::MOST.into()) as u8)
        }
    }
}

impl From<PersonVolume> for Kept {
    fn from(volume: PersonVolume) -> Self {
        Kept {
            percent: volume.percent.into(),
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

/// How loud people are for you, for whoever isn't as loud as usual.
pub type PersonVolumes = BTreeMap<UserId, PersonVolume>;

/// What you chose, as kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "KeptChoices")]
pub(crate) struct Choices {
    /// For whoever isn't as loud as usual.
    own: PersonVolumes,
    /// For people while you have them blocked, who are muted until you choose otherwise.
    /// Apart, so that unblocking someone brings back how loud they were.
    while_blocked: PersonVolumes,
    /// What's kept couldn't be read. These hold for this run only, and what's kept stays
    /// as it is: a version of the app that can read it may come.
    #[serde(skip)]
    unread: bool,
}

/// [`Choices`] as kept, each entry still to be read.
#[derive(Default, Deserialize)]
#[serde(default)]
struct KeptChoices {
    own: BTreeMap<String, serde_json::Value>,
    while_blocked: BTreeMap<String, serde_json::Value>,
}

impl From<KeptChoices> for Choices {
    fn from(kept: KeptChoices) -> Self {
        Choices {
            own: readable(kept.own),
            while_blocked: readable(kept.while_blocked),
            unread: false,
        }
    }
}

/// The entries that can be read: one that can't costs only itself.
fn readable(kept: BTreeMap<String, serde_json::Value>) -> PersonVolumes {
    let all = kept.len();
    let read: PersonVolumes = kept
        .into_iter()
        .filter_map(|(user, volume)| {
            Some((user.parse().ok()?, serde_json::from_value(volume).ok()?))
        })
        .collect();
    if read.len() < all {
        let lost = all - read.len();
        tracing::warn!(lost, "couldn't read how loud some people are");
    }
    read
}

impl Choices {
    /// How loud `user` is for you, `blocked` or not.
    fn of(&self, user: UserId, blocked: bool) -> PersonVolume {
        let own = self.own.get(&user).copied().unwrap_or_default();
        match blocked {
            true => {
                let chosen = self.while_blocked.get(&user).copied();
                chosen.unwrap_or(own.muted(true))
            }
            false => own,
        }
    }

    fn set(&mut self, user: UserId, volume: PersonVolume, blocked: bool) {
        if blocked {
            self.while_blocked.insert(user, volume);
        } else if volume == PersonVolume::default() {
            self.own.remove(&user);
        } else {
            self.own.insert(user, volume);
        }
    }
}

impl ClientHandle {
    /// How loud `user` is for you, in every call on this device. Someone you've blocked
    /// is muted, unless you chose otherwise since.
    pub fn person_volume(&self, user: UserId) -> PersonVolume {
        heard_at(&self.shared, user)
    }

    /// Hear `user` at `volume`: kept on this device, told to nobody, and applied at once
    /// to a call that is up. For someone you've blocked it holds until you unblock them;
    /// then they're as loud as before. Nothing to set for yourself.
    /// [`ClientEvent::PersonVolumesChanged`] follows.
    pub fn set_person_volume(&self, user: UserId, volume: PersonVolume) {
        let sh = &self.shared;
        if user == sh.user.id || self.person_volume(user) == volume {
            return;
        }
        change(sh, |choices| {
            choices.set(user, volume, sh.blocks.contains(user));
            true
        });
        // A call that is up applies it when it hears this.
        let _ = sh.events.send(ClientEvent::PersonVolumesChanged);
    }
}

/// How loud `user` is for you.
pub(crate) fn heard_at(sh: &Shared, user: UserId) -> PersonVolume {
    chosen(sh).of(user, sh.blocks.contains(user))
}

/// How loud everyone is for you who isn't as loud as usual.
pub(crate) fn all(sh: &Shared) -> PersonVolumes {
    let (choices, blocked) = (chosen(sh), sh.blocks.all());
    let people = choices.own.keys().chain(&blocked);
    people
        .map(|user| (*user, choices.of(*user, blocked.contains(user))))
        .filter(|(_, volume)| *volume != PersonVolume::default())
        .collect()
}

/// Whom you've blocked changed: what you chose for someone while they were ends with it.
/// Before [`ClientEvent::BlocksChanged`], when a call that is up looks again.
pub(crate) fn blocks_changed(sh: &Shared) {
    change(sh, |choices| {
        let (blocked, before) = (sh.blocks.all(), choices.while_blocked.len());
        choices
            .while_blocked
            .retain(|user, _| blocked.contains(user));
        choices.while_blocked.len() != before
    });
}

/// Changes your choices, and keeps them if `change` says it did.
fn change(sh: &Shared, change: impl FnOnce(&mut Choices) -> bool) {
    chosen(sh);
    // Queued before letting go, so the cache gets changes in the order made.
    let kept = sh.calls.change_person_volumes(|choices| {
        if !change(choices) || choices.unread {
            return Ok(());
        }
        let json = serde_json::to_string(choices).map_err(|e| e.to_string())?;
        sh.cache.queue_pref(PREF, &json).map_err(|e| e.to_string())
    });
    if let Err(error) = kept {
        tracing::warn!(error, "couldn't keep how loud someone is");
    }
}

/// Your choices, as set this run or kept from an earlier one.
fn chosen(sh: &Shared) -> Arc<Choices> {
    if let Some(choices) = sh.calls.person_volumes() {
        return choices;
    }
    let stored = sh.cache.pref(PREF).map_err(|e| e.to_string());
    let read = stored.and_then(|kept| match kept {
        Some(json) => serde_json::from_str(&json).map_err(|e| e.to_string()),
        None => Ok(Choices::default()),
    });
    let choices = read.unwrap_or_else(|error| {
        tracing::warn!(error, "couldn't read how loud people are");
        Choices {
            unread: true,
            ..Choices::default()
        }
    });
    sh.calls.remember_person_volumes(Arc::new(choices))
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
    fn a_block_mutes_until_you_choose_otherwise_and_leaves_your_own_choice_alone() {
        let (ann, mut choices) = (UserId::new(), Choices::default());
        assert_eq!(choices.of(ann, true), PersonVolume::default().muted(true));
        let (quiet, usual) = (PersonVolume::new(40), PersonVolume::default());
        choices.set(ann, quiet, false);
        assert_eq!(choices.of(ann, true), quiet.muted(true));
        choices.set(ann, usual, true);
        assert_eq!(choices.of(ann, true), usual, "the usual is a choice too");
        assert_eq!(choices.of(ann, false), quiet);
    }

    #[test]
    fn an_entry_that_cant_be_read_costs_only_itself() {
        let [ann, bob, eve] = [UserId::new(), UserId::new(), UserId::new()];
        let kept = format!(
            r#"{{"own":{{"{ann}":{{"percent":300}},"{bob}":{{"loud":true}},"x":{{"percent":5}},
            "{eve}":{{"percent":80,"muted":true,"since":"a newer app"}}}},"rooms":[]}}"#
        );
        let choices: Choices = serde_json::from_str(&kept).unwrap();
        assert_eq!(
            choices.of(ann, false),
            PersonVolume::new(200),
            "the most here"
        );
        assert_eq!(choices.of(bob, false), PersonVolume::default());
        assert_eq!(choices.of(eve, false), PersonVolume::new(80).muted(true));
        let again: Choices =
            serde_json::from_str(&serde_json::to_string(&choices).unwrap()).unwrap();
        assert_eq!(again, choices);
    }

    #[test]
    fn what_was_kept_never_plays_louder_than_the_most() {
        let read = |json: &str| serde_json::from_str::<PersonVolume>(json).unwrap();
        assert_eq!(read(r#"{"percent":255}"#), PersonVolume::new(200));
        let muted = PersonVolume::new(80).muted(true);
        assert_eq!(read(&serde_json::to_string(&muted).unwrap()), muted);
    }
}
