//! The sound of others' shares: a track of its own beside the picture, received and played
//! only while you have that share open, never while you're deafened, and at a volume of
//! your own for each sharer.
//!
//! Everyone else's audio is received as it's published. This isn't: somebody shares to the
//! room, and only who opens the share asked to hear it. So it's subscribed to once it's to be
//! heard, and paused a moment after it isn't any more (paused, not unsubscribed, for the
//! reason at the top of [`super::watch`]), as voices are ([`crate::own_volumes`]).
//!
//! What's played goes through [`Playing`] in libwebrtc's playout, before the mix, as
//! voices go through the leveller ([`crate::even`]): so the echo canceller knows what
//! really comes out of the speakers. It's silent there from the moment you close the share
//! or deafen, without waiting for the media server to stop sending. "Everyone equally
//! loud" never touches it, and its volume touches nobody's voice. While people talk it steps
//! back from that volume ([`crate::quieter`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use livekit::prelude::*;
use livekit::webrtc::native::playout_processing::PlayoutProcessor;
use yapp_client_core::call::ShareVolume;

use super::watch::{as_it_says, tracks_of};
use crate::arriving::open_again;
#[cfg(test)]
use crate::arriving::witness::Witness;
use crate::headless::Hear;
use crate::quieter::{Quieter, StepBack};
use crate::receiving::{self, FADED, SETTLED};

/// Whether audio from `source` is the sound of a share.
pub(crate) fn is_share_sound(source: TrackSource) -> bool {
    source == TrackSource::ScreenshareAudio
}

/// The sound of everybody's shares in one call.
pub(crate) struct ShareSounds {
    /// Held while a track is brought in line with it too, so that of two changes at once
    /// the later one stands.
    state: Mutex<State>,
    /// Says while people talk.
    quieter: Arc<Quieter>,
    /// Headless only: gets what is played.
    ear: Option<Hear>,
    #[cfg(test)]
    witness: Option<Witness>,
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

    /// Plays them as loud as they're to be heard now.
    fn play(&self, deafened: bool) {
        let percent = match self.heard(deafened) {
            true => self.volume.percent(),
            false => 0,
        };
        self.plays_at.store(percent, Ordering::Relaxed);
    }
}

impl State {
    fn hears(&self, identity: &str) -> bool {
        let sharer = self.sharers.get(identity);
        sharer.is_some_and(|sharer| sharer.heard(self.deafened))
    }
}

impl ShareSounds {
    pub(crate) fn new(deafened: bool, quieter: Arc<Quieter>, ear: Option<Hear>) -> Self {
        ShareSounds {
            state: Mutex::new(State {
                deafened,
                sharers: HashMap::new(),
            }),
            quieter,
            ear,
            #[cfg(test)]
            witness: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn witnessed_by(self, witness: Option<Witness>) -> Self {
        ShareSounds { witness, ..self }
    }

    /// Until this is dropped nothing here goes on, as on a machine too busy to.
    #[cfg(test)]
    pub(crate) fn held_up(&self) -> impl Drop + '_ {
        self.lock()
    }

    /// You opened the share of `identity`, or closed it.
    pub(crate) fn open(self: &Arc<Self>, room: &Arc<Room>, identity: &str, open: bool) {
        self.change(room, identity, |sharer| sharer.open = open);
    }

    /// How loud the shares of `identity` play, now and later in this call.
    pub(crate) fn set_volume(
        self: &Arc<Self>,
        room: &Arc<Room>,
        identity: &str,
        volume: ShareVolume,
    ) {
        self.change(room, identity, |sharer| sharer.volume = volume);
    }

    fn change(
        self: &Arc<Self>,
        room: &Arc<Room>,
        identity: &str,
        change: impl FnOnce(&mut Sharer),
    ) {
        let mut state = self.lock();
        let deafened = state.deafened;
        let sharer = state.sharers.entry(identity.to_owned()).or_default();
        let was = sharer.heard(deafened);
        change(sharer);
        self.carry_out(room, identity, sharer, was, deafened);
    }

    /// You're deafened, or not any more.
    pub(crate) fn deafen(self: &Arc<Self>, room: &Arc<Room>, deafened: bool) {
        let mut state = self.lock();
        let before = std::mem::replace(&mut state.deafened, deafened);
        for (identity, sharer) in &state.sharers {
            self.carry_out(room, identity, sharer, sharer.heard(before), deafened);
        }
    }

    /// Plays `sharer` as they are now, at once, and has their sound received or paused.
    fn carry_out(
        self: &Arc<Self>,
        room: &Arc<Room>,
        identity: &str,
        sharer: &Sharer,
        was_heard: bool,
        deafened: bool,
    ) {
        sharer.play(deafened);
        let heard = sharer.heard(deafened);
        if heard && !was_heard {
            ask(room, identity);
        }
        if heard {
            receive(room, identity, true);
        }
        if heard != was_heard {
            self.settle(room, identity);
        }
    }

    /// Goes back to the sound of `identity` after it began or ended: pauses it once it has
    /// faded, and then says once more how it stands.
    fn settle(self: &Arc<Self>, room: &Arc<Room>, identity: &str) {
        let (sounds, room) = (Arc::downgrade(self), Arc::downgrade(room));
        let identity = identity.to_owned();
        yapp_client_core::spawning::spawn(async move {
            tokio::time::sleep(FADED).await;
            // As it is by then: opened again, perhaps.
            if let (Some(sounds), Some(room)) = (sounds.upgrade(), room.upgrade()) {
                let state = sounds.lock();
                receive(&room, &identity, state.hears(&identity));
            }
            tokio::time::sleep(SETTLED).await;
            if let Some(room) = room.upgrade() {
                for sound in sounds_of(&room, &identity) {
                    receiving::say_again(&sound);
                }
            }
        });
    }

    /// `by` published the sound of a share: asked for if it's to be heard.
    pub(crate) fn published(&self, publication: &RemoteTrackPublication, by: &RemoteParticipant) {
        if self.wants(publication, by) {
            publication.set_subscribed(true);
        }
    }

    /// The sound you're to hear is received, whatever closed it ([`open_again`]).
    /// Not while that changes: the next look isn't far.
    pub(crate) fn open_again(&self, room: &Room) {
        let Ok(state) = self.state.try_lock() else {
            return;
        };
        for identity in state.sharers.keys().filter(|who| state.hears(who)) {
            open_again(sounds_of(room, identity));
        }
    }

    /// Whether `publication` of `by` is the sound of a share, and to be heard now.
    pub(crate) fn wants(
        &self,
        publication: &RemoteTrackPublication,
        by: &RemoteParticipant,
    ) -> bool {
        let source = publication.source();
        is_share_sound(source)
            && as_it_says(publication.kind(), source)
            && self.lock().hears(by.identity().as_str())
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
        let playing: Box<dyn PlayoutProcessor> = Box::new(Playing::new(
            sharer.plays_at.clone(),
            self.quieter.step_back(&identity),
        ));
        #[cfg(test)]
        let playing = match &self.witness {
            Some(witness) => witness.over(playing),
            None => playing,
        };
        let playing: Box<dyn PlayoutProcessor> = match self.ear.clone() {
            Some(hear) => Box::new(ToAnEar {
                playing,
                who: identity,
                hear,
            }),
            None => playing,
        };
        track.rtc_track().set_playout_processor(playing);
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

fn sounds_of(room: &Room, identity: &str) -> Vec<RemoteTrackPublication> {
    tracks_of(room, identity, TrackSource::ScreenshareAudio)
}

/// Asks for the sound of the shares of `identity`, now that it's to be heard. Also for one
/// asked for before that never came, as with the picture ([`super::watch`]).
fn ask(room: &Room, identity: &str) {
    for sound in sounds_of(room, identity) {
        if !sound.is_subscribed() {
            sound.set_subscribed(true);
        }
    }
}

/// Has the sound of the shares of `identity` received, or paused.
///
/// It's asked for only to be heard. On its way in it's silent until [`Playing`] has it
/// ([`crate::arriving`]).
fn receive(room: &Room, identity: &str, on: bool) {
    for sound in sounds_of(room, identity) {
        match sound.is_subscribed() {
            true => receiving::set(&sound, on),
            // On its way, `subscribed` decides once it's here.
            false if on && !sound.is_desired() => sound.set_subscribed(true),
            false => {}
        }
    }
}

/// The sound of one share, on the playout thread.
pub(crate) struct Playing {
    at: Arc<AtomicU8>,
    /// How much of that there is while people talk.
    quieter: StepBack,
    /// How much of the last frame was let through, from 0 to 1: a change goes over one
    /// frame (10 ms), as a jump would click.
    was: f32,
}

impl Playing {
    pub(crate) fn new(at: Arc<AtomicU8>, quieter: StepBack) -> Self {
        Playing {
            at,
            quieter,
            was: 0.0,
        }
    }

    /// The frame played `now`.
    pub(crate) fn play(&mut self, now: Instant, num_channels: usize, samples: &mut [i16]) {
        let volume = f32::from(self.at.load(Ordering::Relaxed)) / 100.0;
        let to = volume * self.quieter.next(now, samples);
        let from = std::mem::replace(&mut self.was, to);
        scale(samples, num_channels.max(1), from, to);
    }
}

impl PlayoutProcessor for Playing {
    fn process(&mut self, _sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]) {
        self.play(Instant::now(), num_channels, samples);
    }
}

/// For tests and walks: hands `hear` what would be played of `who`'s share, and plays nothing.
struct ToAnEar {
    playing: Box<dyn PlayoutProcessor>,
    who: String,
    hear: Hear,
}

impl PlayoutProcessor for ToAnEar {
    fn process(&mut self, sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]) {
        self.playing.process(sample_rate_hz, num_channels, samples);
        let first = samples.iter().step_by(num_channels.max(1)).copied();
        (self.hear)(&self.who, &first.collect::<Vec<i16>>());
        samples.fill(0);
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

    /// A share while nobody talks.
    fn playing(at: &Arc<AtomicU8>) -> Playing {
        Playing::new(at.clone(), Arc::new(Quieter::default()).step_back("bo"))
    }

    /// What comes out of frames full of 10 000 and -10 000 (left and right).
    fn played(playing: &mut dyn PlayoutProcessor) -> Vec<i16> {
        let mut samples = [10_000, -10_000].repeat(FRAME);
        playing.process(48_000, 2, &mut samples);
        samples
    }

    #[test]
    fn it_plays_at_its_volume_in_every_channel() {
        let at = Arc::new(AtomicU8::new(50));
        let mut playing = playing(&at);
        played(&mut playing);
        assert_eq!(played(&mut playing), [5_000, -5_000].repeat(FRAME));
        at.store(100, Ordering::Relaxed);
        played(&mut playing);
        assert_eq!(played(&mut playing), [10_000, -10_000].repeat(FRAME));
    }

    #[test]
    fn what_goes_to_an_ear_isnt_played_too() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hears = heard.clone();
        let mut to_an_ear = ToAnEar {
            playing: Box::new(playing(&Arc::new(AtomicU8::new(50)))),
            who: "bo".into(),
            hear: Arc::new(move |who, samples| {
                hears
                    .lock()
                    .unwrap()
                    .push((who.to_owned(), samples.to_vec()));
            }),
        };
        played(&mut to_an_ear);
        assert_eq!(played(&mut to_an_ear), [0].repeat(2 * FRAME));
        let last = heard.lock().unwrap().pop();
        assert_eq!(last, Some(("bo".into(), [5_000].repeat(FRAME))));
    }

    #[test]
    fn a_change_of_volume_doesnt_click() {
        let at = Arc::new(AtomicU8::new(100));
        let mut playing = playing(&at);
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
