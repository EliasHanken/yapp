//! Everyone equally loud: each person's voice is evened out as you hear it, so nobody
//! whispers while someone else shouts. On your side only; nothing they send changes.
//!
//! Their own app already runs automatic gain on their microphone (`crate::noise`), which
//! deals with most of it. This is for what is left: people it leaves quiet or loud (a
//! far-away microphone, noise suppression that eats at the voice), bots, and apps
//! without it.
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
//! ([`is_voice`]): a shared screen's sound and the app's own sounds play as they are.
//!
//! A volume you'd set yourself for one person (there is none yet) belongs after this,
//! or this would even it out again.

mod leveller;
mod limiter;
mod speech;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use livekit::prelude::{RemoteAudioTrack, TrackSource};
use livekit::webrtc::native::playout_processing::PlayoutProcessor;

use leveller::Leveller;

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
    /// dropped.
    pub(crate) fn follow(&self, identity: &str, track: &RemoteAudioTrack) {
        track
            .rtc_track()
            .set_playout_processor(Box::new(self.voice(identity)));
    }

    /// The voice of `identity`, going on from what was learned of it.
    fn voice(&self, identity: &str) -> Voice {
        let leveller = self
            .lock()
            .people
            .entry(identity.to_owned())
            .or_default()
            .clone();
        Voice {
            on: self.on.clone(),
            leveller,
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
    }
}
