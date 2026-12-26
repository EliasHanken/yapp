//! Whom you hear in a call, and how loud: nobody while you're deafened, and everyone else
//! at the volume you chose for them.
//!
//! Someone silent for you (muted, or turned all the way down) plays as silence at once and
//! is paused a moment later, as everyone is while you're deafened: the media server sends
//! nothing of them then. Paused through [`crate::receiving`], never unsubscribed, so a
//! change of mind is heard at once and nothing is negotiated.
//!
//! Both hold from someone's first frame: until our processor is on their track, it's silent
//! ([`crate::arriving`]).
//!
//! Only voices ([`is_a_voice`]): the sound of what someone shares isn't touched here.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use livekit::prelude::*;
use yapp_client_core::call::{PersonVolume, PersonVolumes};

use crate::arriving::open_again;
use crate::asides::is_aside;
use crate::receiving::{self, FADED, SETTLED};
use crate::share::watch::is_a_voice;

#[derive(Debug)]
pub(crate) struct OwnVolumes {
    /// Held while a track is brought in line with it too, so that of two changes at once
    /// the later one stands.
    state: Mutex<State>,
}

#[derive(Debug)]
struct State {
    deafened: bool,
    /// By identity: whoever's volume was asked for so far.
    people: HashMap<String, Person>,
}

#[derive(Debug)]
struct Person {
    volume: PersonVolume,
    /// What their voice plays at ([`crate::even`]), in percent: 0 while you're deafened.
    plays_at: Arc<AtomicU8>,
}

impl Person {
    fn new(volume: PersonVolume, deafened: bool) -> Self {
        Person {
            volume,
            plays_at: Arc::new(AtomicU8::new(percent(volume, deafened))),
        }
    }

    /// Pausing them takes a moment, so what still comes is silent as well.
    fn plays(&self, deafened: bool) {
        let percent = percent(self.volume, deafened);
        self.plays_at.store(percent, Ordering::Relaxed);
    }
}

fn percent(volume: PersonVolume, deafened: bool) -> u8 {
    if deafened || volume.is_silent() {
        0
    } else {
        volume.percent()
    }
}

impl State {
    fn person(&mut self, identity: &str) -> &mut Person {
        let deafened = self.deafened;
        self.people
            .entry(identity.to_owned())
            .or_insert_with(|| Person::new(PersonVolume::default(), deafened))
    }

    fn deafen(&mut self, deafened: bool) {
        self.deafened = deafened;
        for person in self.people.values() {
            person.plays(deafened);
        }
    }

    fn set(&mut self, identity: &str, volume: PersonVolume) {
        let deafened = self.deafened;
        let person = self.person(identity);
        person.volume = volume;
        person.plays(deafened);
    }

    /// Whether the voice of `identity` is to be received.
    fn hears(&self, identity: &str) -> bool {
        let silent = (self.people.get(identity)).is_some_and(|p| p.volume.is_silent());
        !self.deafened && !silent
    }

    /// Receives or pauses the voice of `person`, as it should be.
    fn follow(&self, person: &RemoteParticipant) {
        let hears = self.hears(person.identity().as_str());
        for voice in voices_of(person) {
            receiving::set(&voice, hears);
        }
    }
}

impl OwnVolumes {
    /// `chosen`: how loud you want whom, from the first sound of them.
    pub(crate) fn new(deafened: bool, chosen: PersonVolumes) -> Self {
        OwnVolumes {
            state: Mutex::new(State {
                deafened,
                people: (chosen.into_iter())
                    .map(|(user, volume)| (user.to_string(), Person::new(volume, deafened)))
                    .collect(),
            }),
        }
    }

    /// You're deafened, or not any more.
    pub(crate) fn deafen(&self, room: &Room, deafened: bool) {
        let mut state = self.lock();
        if state.deafened != deafened {
            state.deafen(deafened);
            for person in room.remote_participants().values() {
                state.follow(person);
            }
        }
    }

    /// How loud the voice of `identity` plays, now and later in this call.
    pub(crate) fn set(self: &Arc<Self>, room: &Arc<Room>, identity: &str, volume: PersonVolume) {
        let mut state = self.lock();
        let was_silent = state.person(identity).volume.is_silent();
        state.set(identity, volume);
        drop(state);
        let silent = volume.is_silent();
        if silent == was_silent {
            return;
        }
        if !silent {
            self.follow(room, identity);
        }
        let (volumes, room) = (Arc::downgrade(self), Arc::downgrade(room));
        let identity = identity.to_owned();
        yapp_client_core::spawning::spawn(async move {
            if silent {
                tokio::time::sleep(FADED).await;
                // As they are by then: heard again, perhaps.
                if let (Some(volumes), Some(room)) = (volumes.upgrade(), room.upgrade()) {
                    volumes.follow(&room, &identity);
                }
            }
            tokio::time::sleep(SETTLED).await;
            if let Some(room) = room.upgrade() {
                let person = named(&room, &identity);
                for voice in person.iter().flat_map(voices_of) {
                    receiving::say_again(&voice);
                }
            }
        });
    }

    /// Audio of `identity` arrives from now on; what it plays at, if it's their voice.
    pub(crate) fn arrived(
        &self,
        publication: &RemoteTrackPublication,
        identity: &str,
    ) -> Arc<AtomicU8> {
        let mut state = self.lock();
        // Only then: a track is heard as it arrives.
        if is_a_voice(publication) && !state.hears(identity) {
            receiving::set(publication, false);
        }
        state.person(identity).plays_at.clone()
    }

    /// What the voice of `identity` plays at, however it arrives.
    pub(crate) fn plays_at(&self, identity: &str) -> Arc<AtomicU8> {
        self.lock().person(identity).plays_at.clone()
    }

    /// Until this is dropped nothing here goes on, as on a machine too busy to.
    #[cfg(test)]
    pub(crate) fn held_up(&self) -> impl Drop + '_ {
        self.lock()
    }

    /// Whoever you're to hear is received, whatever closed them ([`open_again`]).
    /// Not while that changes: the next look isn't far.
    pub(crate) fn open_again(&self, room: &Room) {
        let Ok(state) = self.state.try_lock() else {
            return;
        };
        for person in room.remote_participants().values() {
            if state.hears(person.identity().as_str()) {
                open_again(voices_of(person));
            }
        }
    }

    fn follow(&self, room: &Room, identity: &str) {
        let state = self.lock();
        if let Some(person) = named(room, identity) {
            state.follow(&person);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn named(room: &Room, identity: &str) -> Option<RemoteParticipant> {
    let identity = ParticipantIdentity::from(identity.to_owned());
    room.remote_participants().remove(&identity)
}

/// What `person` publishes that is a voice, and that you're to hear: not what they say
/// aside to others.
fn voices_of(person: &RemoteParticipant) -> impl Iterator<Item = RemoteTrackPublication> {
    let published = person.track_publications().into_values();
    published.filter(|track| is_a_voice(track) && (!is_aside(track) || track.is_desired()))
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;

    use super::*;

    #[test]
    fn someone_silent_for_you_isnt_received_nor_anyone_while_youre_deafened() {
        let volumes = OwnVolumes::new(false, PersonVolumes::new());
        let mut state = volumes.lock();
        let quiet = PersonVolume::new(40);
        state.set("ann", quiet.muted(true));
        assert!(!state.hears("ann"));
        assert!(state.hears("bob"), "only them");
        state.set("ann", PersonVolume::new(0));
        assert!(!state.hears("ann"), "all the way down");
        state.set("ann", quiet);
        assert!(state.hears("ann"));
        state.deafened = true;
        assert!(!state.hears("bob"), "deafened");
    }

    /// Pausing what comes takes a moment, and what's chosen is known before anyone is heard.
    #[test]
    fn nobody_plays_while_youre_deafened_nor_someone_muted_from_the_first_frame() {
        let (ann, bob) = (UserId::new(), UserId::new());
        let muted = PersonVolumes::from([(ann, PersonVolume::new(40).muted(true))]);
        let plays_at = |volumes: &OwnVolumes, who: UserId| {
            let mut state = volumes.lock();
            let at = &state.person(&who.to_string()).plays_at;
            at.load(Ordering::Relaxed)
        };
        let volumes = OwnVolumes::new(false, muted.clone());
        assert_eq!([ann, bob].map(|who| plays_at(&volumes, who)), [0, 100]);

        let volumes = OwnVolumes::new(true, muted);
        assert_eq!([ann, bob].map(|who| plays_at(&volumes, who)), [0, 0]);
        volumes.lock().set(&ann.to_string(), PersonVolume::new(40));
        assert_eq!(plays_at(&volumes, ann), 0, "chosen while deafened");
        volumes.lock().deafen(false);
        assert_eq!([ann, bob].map(|who| plays_at(&volumes, who)), [40, 100]);
        volumes.lock().deafen(true);
        assert_eq!([ann, bob].map(|who| plays_at(&volumes, who)), [0, 0]);
    }

    #[test]
    fn a_voice_plays_at_what_was_chosen_before_or_after_it_arrives() {
        let volumes = OwnVolumes::new(false, PersonVolumes::new());
        let mut state = volumes.lock();
        let plays_at = |state: &mut State, who| {
            let at = &state.person(who).plays_at;
            at.load(Ordering::Relaxed)
        };
        assert_eq!(plays_at(&mut state, "bob"), 100, "nothing chosen");
        let arrived = state.person("bob").plays_at.clone();
        state.set("bob", PersonVolume::new(150));
        assert_eq!(arrived.load(Ordering::Relaxed), 150);
        state.set("bob", PersonVolume::new(150).muted(true));
        assert_eq!(arrived.load(Ordering::Relaxed), 0);
        state.set("ann", PersonVolume::new(40));
        assert_eq!(plays_at(&mut state, "ann"), 40);
    }
}
