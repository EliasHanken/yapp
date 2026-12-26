//! Whose talking aside you hear (docs/plans/2026-12-22-side-talk.md). Someone talks to a few
//! in the call in a second microphone track. Your app plays one only while our server says
//! that it's meant for you; without that word, a voice would speak to you alone and nothing
//! would say so.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use livekit::prelude::*;

use crate::arriving::open_again;
use crate::even::is_voice;

/// What the second microphone track is called.
pub(crate) const NAME: &str = "aside";

/// Whether `publication` is your own second track.
pub(crate) fn is_ours(publication: &LocalTrackPublication) -> bool {
    is_voice(publication.source()) && publication.name() == NAME
}

/// Whether `publication` is someone's talking aside, to go by its name.
pub(crate) fn is_aside(publication: &RemoteTrackPublication) -> bool {
    is_voice(publication.source()) && publication.name() == NAME
}

/// Whose talking aside is meant for you now, by identity.
#[derive(Debug, Default)]
pub(crate) struct ForYou(Mutex<HashSet<String>>);

impl ForYou {
    /// It's `whose` from now on: heard in `room` as soon as it comes, and nobody else's.
    pub(crate) fn set(&self, room: &Room, whose: HashSet<String>) {
        // Held throughout, so of two changes at once the later stands.
        let mut now = self.lock();
        *now = whose;
        for person in room.remote_participants().values() {
            let hears = now.contains(person.identity().as_str());
            for publication in person.track_publications().values() {
                if is_aside(publication) {
                    hear(publication, hears);
                }
            }
        }
    }

    /// `by` published a track: you hear it if it's a talking aside meant for you.
    pub(crate) fn published(&self, publication: &RemoteTrackPublication, by: &RemoteParticipant) {
        let now = self.lock();
        if is_aside(publication) && now.contains(by.identity().as_str()) {
            hear(publication, true);
        }
    }

    /// What's meant for you is received, whatever closed it ([`open_again`]).
    /// Not while that changes: the next look isn't far.
    pub(crate) fn open_again(&self, room: &Room) {
        let Ok(now) = self.0.try_lock() else {
            return;
        };
        for person in room.remote_participants().values() {
            if now.contains(person.identity().as_str()) {
                let tracks = person.track_publications().into_values();
                open_again(tracks.filter(is_aside));
            }
        }
    }

    pub(crate) fn wants(
        &self,
        publication: &RemoteTrackPublication,
        by: &RemoteParticipant,
    ) -> bool {
        is_aside(publication) && self.lock().contains(by.identity().as_str())
    }

    fn lock(&self) -> MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn hear(publication: &RemoteTrackPublication, hears: bool) {
    if publication.is_desired() == hears {
        return;
    }
    if !hears && let Some(RemoteTrack::Audio(track)) = publication.track() {
        // At once: until the media server has heard of it, more of it comes.
        track.disable();
    }
    publication.set_subscribed(hears);
}
