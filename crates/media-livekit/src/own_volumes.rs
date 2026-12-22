//! Whom you hear in a call, and how loud: nobody while you're deafened, and everyone else
//! at the volume you chose for them.
//!
//! Someone silent for you (muted, or turned all the way down) plays as silence at once and
//! is paused a moment later, as everyone is while you're deafened: the media server sends
//! nothing of them then. Paused through [`crate::receiving`], never unsubscribed, so a
//! change of mind is heard at once and nothing is negotiated.
//!
//! Only voices: the sound of what someone shares isn't touched by their volume.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use livekit::prelude::*;
use yapp_client_core::call::PersonVolume;

use crate::even::is_voice;
use crate::receiving;

/// How long someone just silenced is received still. Pausing a track cuts it off where it
/// is, which clicks: by now they've faded out (10 ms, once the next frame is played).
const FADED: Duration = Duration::from_millis(100);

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
    /// What their voice plays at ([`crate::even`]), in percent.
    plays_at: Arc<AtomicU8>,
}

impl Default for Person {
    fn default() -> Self {
        let volume = PersonVolume::default();
        Person {
            volume,
            plays_at: Arc::new(AtomicU8::new(volume.percent())),
        }
    }
}

impl Person {
    fn set(&mut self, volume: PersonVolume) {
        self.volume = volume;
        let percent = if volume.is_silent() {
            0
        } else {
            volume.percent()
        };
        self.plays_at.store(percent, Ordering::Relaxed);
    }
}

impl State {
    fn person(&mut self, identity: &str) -> &mut Person {
        self.people.entry(identity.to_owned()).or_default()
    }

    /// Whether audio of `identity` from `source` is to be received.
    fn hears(&self, identity: &str, source: TrackSource) -> bool {
        let silent = (self.people.get(identity)).is_some_and(|p| p.volume.is_silent());
        !self.deafened && !(silent && is_voice(source))
    }

    /// Receives or pauses the audio of `person`, as it should be.
    fn follow(&self, person: &RemoteParticipant) {
        let identity = person.identity();
        for publication in person.track_publications().values() {
            if publication.kind() == TrackKind::Audio {
                let hears = self.hears(identity.as_str(), publication.source());
                receiving::set(publication, hears);
            }
        }
    }
}

impl OwnVolumes {
    pub(crate) fn new(deafened: bool) -> Self {
        OwnVolumes {
            state: Mutex::new(State {
                deafened,
                people: HashMap::new(),
            }),
        }
    }

    /// You're deafened, or not any more.
    pub(crate) fn deafen(&self, room: &Room, deafened: bool) {
        let mut state = self.lock();
        if state.deafened != deafened {
            state.deafened = deafened;
            for person in room.remote_participants().values() {
                state.follow(person);
            }
        }
    }

    /// How loud the voice of `identity` plays, now and later in this call.
    pub(crate) fn set(self: &Arc<Self>, room: &Arc<Room>, identity: &str, volume: PersonVolume) {
        self.lock().person(identity).set(volume);
        if !volume.is_silent() {
            self.follow(room, identity);
            return;
        }
        let (volumes, room) = (Arc::downgrade(self), Arc::downgrade(room));
        let identity = identity.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(FADED).await;
            // As they are by then: heard again, perhaps.
            if let (Some(volumes), Some(room)) = (volumes.upgrade(), room.upgrade()) {
                volumes.follow(&room, &identity);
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
        if !state.hears(identity, publication.source()) {
            receiving::set(publication, false);
        }
        state.person(identity).plays_at.clone()
    }

    fn follow(&self, room: &Room, identity: &str) {
        let state = self.lock();
        let identity = ParticipantIdentity::from(identity.to_owned());
        if let Some(person) = room.remote_participants().get(&identity) {
            state.follow(person);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_silent_for_you_isnt_received_but_what_they_share_is() {
        let volumes = OwnVolumes::new(false);
        let mut state = volumes.lock();
        let quiet = PersonVolume::new(40);
        state.person("ann").set(quiet.muted(true));
        assert!(!state.hears("ann", TrackSource::Microphone));
        assert!(state.hears("ann", TrackSource::ScreenshareAudio));
        assert!(state.hears("bob", TrackSource::Microphone), "only them");
        state.person("ann").set(PersonVolume::new(0));
        assert!(
            !state.hears("ann", TrackSource::Microphone),
            "all the way down"
        );
        state.person("ann").set(quiet);
        assert!(state.hears("ann", TrackSource::Microphone));
        state.deafened = true;
        for source in [TrackSource::Microphone, TrackSource::ScreenshareAudio] {
            assert!(!state.hears("bob", source), "deafened");
        }
    }

    #[test]
    fn a_voice_plays_at_what_was_chosen_before_or_after_it_arrives() {
        let volumes = OwnVolumes::new(false);
        let mut state = volumes.lock();
        let plays_at = |state: &mut State, who| {
            let at = &state.person(who).plays_at;
            at.load(Ordering::Relaxed)
        };
        assert_eq!(plays_at(&mut state, "bob"), 100, "nothing chosen");
        let arrived = state.person("bob").plays_at.clone();
        state.person("bob").set(PersonVolume::new(150));
        assert_eq!(arrived.load(Ordering::Relaxed), 150);
        state.person("bob").set(PersonVolume::new(150).muted(true));
        assert_eq!(arrived.load(Ordering::Relaxed), 0);
        state.person("ann").set(PersonVolume::new(40));
        assert_eq!(plays_at(&mut state, "ann"), 40);
    }
}
