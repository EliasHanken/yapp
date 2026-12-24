//! Everyone equally loud: each person's voice is evened out as you hear it, so nobody
//! whispers while someone else shouts. On your side only; nothing they send changes.
//!
//! Their own app already turns them up from how loud they usually are (`crate::noise`),
//! but only so far, as the people around them come up too. This does the rest: people it
//! leaves quiet or loud (a quiet or far-away microphone, noise suppression that eats at
//! the voice), bots, and apps without it.
//!
//! Each person has a [`Leveller`]. It measures how loud they are while they speak
//! ([`speech`]), moves their volume slowly towards what everyone gets, and holds back
//! peaks a boost would clip ([`limiter`]). It works in place on each 10 ms frame, so it
//! adds no delay, and it doesn't allocate.
//!
//! It runs in libwebrtc's playout, between one person's jitter buffer and the mixer
//! (third_party/README.md, "playout processing"): before the mix, so each person has a
//! volume of their own, and before the echo canceller's reference, which is taken from
//! the mix, so echo cancellation knows what is really played. Only microphones get one
//! ([`is_voice`]): a shared screen's sound has a volume of its own
//! ([`crate::share::sound`]), and the app's own sounds play as they are.
//!
//! Your own volume for one person ([`own`]) comes right after, on or off: before it,
//! this would even it out again. Whom you hear at all is [`crate::own_volumes`]'s.

mod leveller;
mod limiter;
mod own;
mod speech;
#[cfg(test)]
mod tests;
mod turn;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use livekit::prelude::{RemoteAudioTrack, TrackSource};
use livekit::webrtc::native::playout_processing::PlayoutProcessor;

#[cfg(test)]
use crate::arriving::witness::Witness;

use leveller::Leveller;
use own::Own;
pub(crate) use speech::Hearing;
pub(crate) use turn::Turn;

/// Whether audio from `source` is someone's voice: heard by everyone, and evened out.
pub(crate) fn is_voice(source: TrackSource) -> bool {
    source == TrackSource::Microphone
}

/// Everyone's levellers in the call, and whether they run. Outlives a connection: kept
/// by the engine, so someone's volume is remembered when they or you connect again.
/// Never leaves memory.
#[derive(Debug, Default)]
pub(crate) struct EvenVoices {
    on: Arc<AtomicBool>,
    heard: Mutex<Heard>,
    #[cfg(test)]
    witness: Mutex<Option<Witness>>,
}

/// Who was heard in a room, by identity.
#[derive(Debug, Default)]
struct Heard {
    room: String,
    people: HashMap<String, Arc<Mutex<Leveller>>>,
}

impl EvenVoices {
    /// Even voices out, or play them as they come; at once, in a call too.
    pub(crate) fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    /// The call is in `room` now. Another room than the last one starts afresh; the same
    /// one (connected again) keeps what was learned.
    pub(crate) fn enter(&self, room: &str) {
        let mut heard = self.lock();
        if heard.room != room {
            *heard = Heard {
                room: room.to_owned(),
                people: HashMap::new(),
            };
        }
    }

    /// Evens out `track`, the voice of `identity`, from its next frame until it is
    /// dropped, and then plays it at `own` percent, as that changes.
    pub(crate) fn follow(&self, identity: &str, track: &RemoteAudioTrack, own: Arc<AtomicU8>) {
        let voice: Box<dyn PlayoutProcessor> = Box::new(self.voice(identity, own));
        #[cfg(test)]
        let voice = match &*self.witness.lock().unwrap() {
            Some(witness) => witness.over(voice),
            None => voice,
        };
        track.rtc_track().set_playout_processor(voice);
    }

    /// `witness` sees what's played of each voice that comes from now on.
    #[cfg(test)]
    pub(crate) fn witnessed_by(&self, witness: Witness) {
        *self.witness.lock().unwrap() = Some(witness);
    }

    /// The voice of `identity`, going on from what was learned of it.
    fn voice(&self, identity: &str, own: Arc<AtomicU8>) -> Voice {
        let leveller = self
            .lock()
            .people
            .entry(identity.to_owned())
            .or_default()
            .clone();
        Voice {
            on: self.on.clone(),
            leveller,
            own: Own::new(own),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// One track of someone's voice, on the playout thread.
struct Voice {
    on: Arc<AtomicBool>,
    /// Shared with the same person's next track, not with another thread at work: only
    /// the playout thread ever locks it, so it never waits.
    leveller: Arc<Mutex<Leveller>>,
    own: Own,
}

impl PlayoutProcessor for Voice {
    fn process(&mut self, sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]) {
        let Ok(rate) = u32::try_from(sample_rate_hz) else {
            return;
        };
        let on = self.on.load(Ordering::Relaxed);
        self.leveller
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .process(on, rate, num_channels, samples);
        self.own.process(num_channels, samples);
    }
}
