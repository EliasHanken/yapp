//! The sound of others' shares: a track of its own beside the picture, received and played
//! only while you have that share open, never while you're deafened, and at a volume of
//! your own for each sharer.
//!
//! Everyone else's audio is received as it's published. This isn't: somebody shares to the
//! room, and only who opens the share asked to hear it. So it's subscribed to once the
//! share is opened, and paused when it's closed again (paused, not unsubscribed, for the
//! reason at the top of [`super::watch`]).
//!
//! What's played goes through [`Playing`] in libwebrtc's playout, before the mix, as
//! voices go through the leveller ([`crate::even`]): so the echo canceller knows what
//! really comes out of the speakers. It's silent there from the moment you close the share
//! or deafen, without waiting for the media server to stop sending. "Everyone equally
//! loud" never touches it, and its volume touches nobody's voice.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use livekit::prelude::*;
use livekit::webrtc::native::playout_processing::PlayoutProcessor;
use yapp_client_core::call::ShareVolume;

use super::watch::{as_it_says, tracks_of};
use crate::headless::Hear;
use crate::receiving;

/// Whether audio from `source` is the sound of a share.
pub(crate) fn is_share_sound(source: TrackSource) -> bool {
    source == TrackSource::ScreenshareAudio
}

/// The sound of everybody's shares in one call.
pub(crate) struct ShareSounds {
    /// Held while a track is brought in line with it too, so that of two changes at once
    /// the later one stands.
    state: Mutex<State>,
    /// Headless only: gets what is played.
    ear: Option<Hear>,
}

struct State {
    deafened: bool,
    /// By the sharer's identity.
    sharers: HashMap<String, Sharer>,
}

/// One person's shares, as you hear them.
#[derive(Default)]
struct Sharer {
    /// You have their share open.
    open: bool,
    volume: ShareVolume,
    /// What [`Playing`] goes by: the volume in percent, 0 while it isn't to be heard.
    plays_at: Arc<AtomicU8>,
}

impl Sharer {
    fn heard(&self, deafened: bool) -> bool {
        self.open && !deafened && self.volume != ShareVolume::SILENT
    }
}

impl ShareSounds {
    pub(crate) fn new(deafened: bool, ear: Option<Hear>) -> Self {
        ShareSounds {
            state: Mutex::new(State {
                deafened,
                sharers: HashMap::new(),
            }),
            ear,
        }
    }

    /// You opened the share of `identity`, or closed it.
    pub(crate) fn open(&self, room: &Room, identity: &str, open: bool) {
        self.change(room, identity, |sharer| sharer.open = open);
    }

    /// How loud the shares of `identity` play, now and later in this call.
    pub(crate) fn set_volume(&self, room: &Room, identity: &str, volume: ShareVolume) {
        self.change(room, identity, |sharer| sharer.volume = volume);
    }

    fn change(&self, room: &Room, identity: &str, change: impl FnOnce(&mut Sharer)) {
        let mut state = self.lock();
        let deafened = state.deafened;
        let sharer = state.sharers.entry(identity.to_owned()).or_default();
        change(sharer);
        follow(room, identity, sharer, deafened);
    }

    /// You're deafened, or not any more.
    pub(crate) fn deafen(&self, room: &Room, deafened: bool) {
        let mut state = self.lock();
        state.deafened = deafened;
        for (identity, sharer) in &state.sharers {
            follow(room, identity, sharer, deafened);
        }
    }

    /// `by` published the sound of a share: asked for if you have that share open.
    pub(crate) fn published(&self, publication: &RemoteTrackPublication, by: &RemoteParticipant) {
        let state = self.lock();
        let identity = by.identity();
        let open = (state.sharers.get(identity.as_str())).is_some_and(|sharer| sharer.open);
        if open && as_it_says(publication.kind(), publication.source()) {
            publication.set_subscribed(true);
        }
    }

    /// The sound of a share of `by` arrives from now on. You may have closed the share
    /// meanwhile.
    pub(crate) fn subscribed(
        &self,
        track: &RemoteAudioTrack,
        publication: &RemoteTrackPublication,
        by: &RemoteParticipant,
    ) {
        let mut state = self.lock();
        let deafened = state.deafened;
        let identity = by.identity().to_string();
        let sharer = state.sharers.entry(identity.clone()).or_default();
        track
            .rtc_track()
            .set_playout_processor(Box::new(Playing::new(
                sharer.plays_at.clone(),
                self.ear.clone().map(|ear| (identity, ear)),
            )));
        receiving::set(publication, sharer.heard(deafened));
    }

    /// The call is over: nothing more is heard.
    pub(crate) fn clear(&self) {
        for (_, sharer) in self.lock().sharers.drain() {
            sharer.plays_at.store(0, Ordering::Relaxed);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Brings what's played and received of the shares of `identity` in line with `sharer`.
fn follow(room: &Room, identity: &str, sharer: &Sharer, deafened: bool) {
    let heard = sharer.heard(deafened);
    let plays_at = if heard { sharer.volume.percent() } else { 0 };
    sharer.plays_at.store(plays_at, Ordering::Relaxed);
    for sound in tracks_of(room, identity, TrackSource::ScreenshareAudio) {
        match sound.is_subscribed() {
            true => receiving::set(&sound, heard),
            // On its way, `subscribed` decides once it's here.
            false if sharer.open && !sound.is_desired() => sound.set_subscribed(true),
            false => {}
        }
    }
}

/// The sound of one share, on the playout thread.
struct Playing {
    at: Arc<AtomicU8>,
    /// How much of the last frame was let through, from 0 to 1: a change goes over one
    /// frame (10 ms), as a jump would click.
    was: f32,
    /// Headless only: gets what's played, as from this person.
    ear: Option<(String, Hear)>,
}

impl Playing {
    fn new(at: Arc<AtomicU8>, ear: Option<(String, Hear)>) -> Self {
        Playing { at, was: 0.0, ear }
    }
}

impl PlayoutProcessor for Playing {
    fn process(&mut self, _sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]) {
        let to = f32::from(self.at.load(Ordering::Relaxed)) / 100.0;
        let from = std::mem::replace(&mut self.was, to);
        scale(samples, num_channels.max(1), from, to);
        if let Some((who, hear)) = &self.ear {
            let first: Vec<i16> = samples
                .iter()
                .step_by(num_channels.max(1))
                .copied()
                .collect();
            hear(who, &first);
        }
    }
}

/// Lets through `from` of `samples` at the start, and evenly on to `to` at the end; all
/// channels alike.
fn scale(samples: &mut [i16], channels: usize, from: f32, to: f32) {
    if from == 1.0 && to == 1.0 {
        return;
    }
    let steps = (samples.len() / channels).max(1) as f32;
    for (n, moment) in samples.chunks_mut(channels).enumerate() {
        let gain = from + (to - from) * (n + 1) as f32 / steps;
        for sample in moment {
            // In range: the gain is never above 1.
            *sample = (f32::from(*sample) * gain).round() as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 480;

    /// What comes out of frames full of 10 000 and -10 000 (left and right).
    fn played(playing: &mut Playing) -> Vec<i16> {
        let mut samples = [10_000, -10_000].repeat(FRAME);
        playing.process(48_000, 2, &mut samples);
        samples
    }

    #[test]
    fn it_plays_at_its_volume_in_every_channel() {
        let at = Arc::new(AtomicU8::new(50));
        let mut playing = Playing::new(at.clone(), None);
        played(&mut playing);
        assert_eq!(played(&mut playing), [5_000, -5_000].repeat(FRAME));
        at.store(100, Ordering::Relaxed);
        played(&mut playing);
        assert_eq!(played(&mut playing), [10_000, -10_000].repeat(FRAME));
    }

    #[test]
    fn a_change_of_volume_doesnt_click() {
        let at = Arc::new(AtomicU8::new(100));
        let mut playing = Playing::new(at.clone(), None);
        let mut left: Vec<i16> = played(&mut playing).into_iter().step_by(2).collect();
        at.store(0, Ordering::Relaxed);
        left.extend(played(&mut playing).into_iter().step_by(2));
        let steps = left.windows(2).map(|w| (w[1] - w[0]).abs());
        assert!(steps.max() <= Some(22), "a 480th of the way at a time");
        assert_eq!(left[2 * FRAME - 1], 0);
        assert!(
            played(&mut playing).iter().all(|s| *s == 0),
            "and silent on"
        );
    }

    #[test]
    fn heard_only_while_open_and_not_deafened_and_not_turned_all_the_way_down() {
        let sharer = |open, percent| Sharer {
            open,
            volume: ShareVolume::new(percent),
            ..Sharer::default()
        };
        assert!(sharer(true, 1).heard(false));
        assert!(!sharer(false, 100).heard(false), "not opened");
        assert!(!sharer(true, 100).heard(true), "deafened");
        assert!(!sharer(true, 0).heard(false), "turned down");
    }
}
