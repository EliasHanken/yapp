//! A soundboard's sounds (docs/plans/2026-12-22-soundboard.md): each made equally loud, a
//! little under the voices ([`EvenSound`]), and played in a call ([`CallSounds`]) or on
//! speakers an app opened itself ([`Sounding`]). One is made out of a file someone has
//! ([`Original`]).
//!
//! In a call a sound goes into the mix with the voices (third_party/README.md,
//! `PlayoutSourceSlot`): it plays on the call's speakers, echo cancellation takes it out of
//! your microphone, and what you send never has it otherwise.

mod elsewhere;
mod even;
mod original;
#[cfg(test)]
mod original_tests;
#[cfg(test)]
mod tests;
mod wav;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::native::playout_source::{PlayoutSource, PlayoutSourceSlot};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use yapp_client_core::call::{CallError, SoundRoute, SoundToPlay, StopSound};

pub use elsewhere::READING;
pub use even::EvenSound;
pub use original::{NoSound, Original};

/// What ends early fades out this fast, or it would click.
const FADE_MS: f32 = 5.0;
/// 16-bit samples, and the -1 to 1 worked with here.
const PCM: f32 = 32_768.0;
/// How long after its end a sound is taken out of the mix: it's silent from the end on.
const TAKEN_OUT_AFTER: Duration = Duration::from_millis(500);

/// A sound as it plays, asked for by whatever plays it. Real-time safe.
pub struct Sounding {
    sound: EvenSound,
    next: usize,
    volume: f32,
    stop: StopSound,
    /// From 1 to 0 once it's stopped, and how much of that a sample takes.
    loud: f32,
    fade: f32,
}

impl Sounding {
    /// `volume` is from 0 to 1.
    pub fn new(sound: EvenSound, volume: f32, stop: StopSound) -> Sounding {
        Sounding {
            next: 0,
            volume: volume.clamp(0.0, 1.0),
            loud: if stop.is_stopped() { 0.0 } else { 1.0 },
            stop,
            fade: 1_000.0 / (FADE_MS * sound.rate() as f32),
            sound,
        }
    }

    /// Fills `out` (interleaved frames of `channels`), the same on every channel, with
    /// silence once it's over.
    pub fn play(&mut self, out: &mut [f32], channels: usize) {
        let stopped = self.stop.is_stopped();
        for frame in out.chunks_mut(channels.max(1)) {
            frame.fill(self.next_sample(stopped));
        }
    }

    pub fn is_over(&self) -> bool {
        self.loud <= 0.0 || self.next >= self.sound.samples().len()
    }

    fn next_sample(&mut self, stopped: bool) -> f32 {
        if stopped {
            self.loud = (self.loud - self.fade).max(0.0);
        }
        let Some(sample) = self.sound.samples().get(self.next) else {
            return 0.0;
        };
        self.next += 1;
        sample * self.volume * self.loud
    }
}

impl PlayoutSource for Sounding {
    fn fill(&mut self, samples: &mut [i16]) -> bool {
        if self.is_over() {
            return false;
        }
        let stopped = self.stop.is_stopped();
        for sample in samples {
            // In range: evening out leaves it well below full scale.
            *sample = (self.next_sample(stopped) * PCM) as i16;
        }
        true
    }
}

/// The sounds of one call. Clones are the same call's.
#[derive(Clone)]
pub(crate) struct CallSounds {
    slot: PlayoutSourceSlot,
    /// Whether anyone is heard in this very call. The slot is every call's: voices of one
    /// that is still being left are in its mix too, and a sound among them ends with them.
    hears: Arc<dyn Fn() -> bool + Send + Sync>,
    call: Arc<Mutex<InCall>>,
}

#[derive(Default)]
struct InCall {
    ended: bool,
    /// Which of the sounds in the slot was this call's last ([`PLAYED`]).
    last: Option<u64>,
}

/// The sounds put in the slot so far. Every call shares the slot: one that ends after the
/// next one played something leaves that in place. Held while the slot changes.
static PLAYED: Mutex<u64> = Mutex::new(0);

fn played() -> MutexGuard<'static, u64> {
    PLAYED.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CallSounds {
    /// `hears` says whether anyone is heard in the call now.
    pub(crate) fn new(hears: impl Fn() -> bool + Send + Sync + 'static) -> CallSounds {
        CallSounds::with(LkRuntime::instance().pc_factory().playout_source(), hears)
    }

    fn with(
        slot: PlayoutSourceSlot,
        hears: impl Fn() -> bool + Send + Sync + 'static,
    ) -> CallSounds {
        CallSounds {
            slot,
            hears: Arc::new(hears),
            call: Arc::default(),
        }
    }

    /// Plays `sound` in place of this call's last one, unless nobody is heard in it now:
    /// then nothing here does.
    pub(crate) async fn play(self, sound: SoundToPlay) -> Result<SoundRoute, CallError> {
        let stopped = |e| CallError::Sound(format!("reading a sound stopped: {e}"));
        // Decoding five seconds is too much for an async worker.
        let file = sound.file.clone();
        let even = tokio::task::spawn_blocking(move || EvenSound::read(&file))
            .await
            .map_err(stopped)?
            .map_err(CallError::Sound)?;
        // Stopped while it was read: it mustn't take the place of the one after it.
        if sound.stop.is_stopped() {
            return Ok(SoundRoute::Call);
        }
        let length = even.length();
        let Some(number) = self.put(Sounding::new(even, sound.volume, sound.stop)) else {
            return Ok(SoundRoute::Speakers);
        };
        yapp_client_core::spawning::spawn(async move {
            tokio::time::sleep(length + TAKEN_OUT_AFTER).await;
            self.take_out(number);
        });
        Ok(SoundRoute::Call)
    }

    /// Its number in [`PLAYED`]; `None`, and it's dropped, if nobody is heard or the call
    /// is over.
    fn put(&self, sounding: Sounding) -> Option<u64> {
        if !(self.hears)() {
            return None;
        }
        let mut call = self.lock();
        let mut played = played();
        if call.ended || !self.slot.set(Box::new(sounding)) {
            return None;
        }
        *played += 1;
        call.last = Some(*played);
        call.last
    }

    /// Take out sound `number`, if it's still the one in the slot.
    fn take_out(&self, number: u64) {
        // Held by name: in the condition itself it would be let go of before the block.
        let played = played();
        if *played == number {
            self.slot.clear();
        }
    }

    /// The call is over: its sound is too, and none starts.
    pub(crate) fn end(&self) {
        let mut call = self.lock();
        call.ended = true;
        if let Some(number) = call.last.take() {
            self.take_out(number);
        }
    }

    fn lock(&self) -> MutexGuard<'_, InCall> {
        self.call.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
