//! The capture processor: Strong's suppressor and its fallbacks, then every preset's
//! steady volume and, with Strong, the people around you turned down ([`super::near`]),
//! on each 10 ms frame the microphone captured (see the module above).
//!
//! [`CaptureNoise`] lives where the audio is (libwebrtc's capture thread, or a headless
//! call's sender); [`NoiseControl`] is how the call steers it and reads what it does.
//! They share only atomics, a clock, and a slot the model is handed over in: the audio
//! thread never blocks on the control side (it only ever `try_lock`s the slot), and
//! never frees anything big (an unused model stays until the processor is dropped).

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicI16, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use livekit::webrtc::native::capture_processing::CaptureProcessor;
use yapp_client_core::call::{NoiseFallback, VoiceLevel};

use super::budget::Budget;
use super::clock::{self, Clock, SharedClock};
use super::dfn3::Dfn3;
use super::frames::{Counters, FrameCounts};
use super::line::Line;
use super::near::{How, Near};
use super::offload::{Offloaded, Timely};
use super::resample::Resampler;
use super::rnnoise::Rnnoise;
use super::{FRAME, RATE, Suppressor};

/// What RNNoise may take of a frame (it takes about 0.03 ms): past this, the machine
/// can't keep up with even the light suppressor.
const RNNOISE_BUDGET: Duration = Duration::from_millis(3);
/// No frame for this long is a gap in capture (muted, a device switch): what the
/// suppressors hold from before it is stale.
const GAP: Duration = Duration::from_millis(100);
/// This many frames of nothing at all, not even noise, are one too: what the gate has the
/// processor hear while you're muted (`crate::gate`).
const SHUT: u32 = 30;
/// How long after falling back for being too slow the processor tries again (Fast voice
/// slice 4b: once, on a busy machine, Strong fell back for a whole call). Each time it
/// falls back again it waits twice as long, up to [`COOL_DOWN_MAX`]: a machine that
/// really is too slow pays for a failed try (a few stand-ins, then a fresh start: about
/// 70 ms of quiet) at most once each five minutes.
pub(super) const COOL_DOWN: Duration = Duration::from_secs(30);
pub(super) const COOL_DOWN_MAX: Duration = Duration::from_secs(300);
/// DFN3 running this long without falling back: the next fallback waits [`COOL_DOWN`]
/// again, as one long call's busy moments are hours apart.
pub(super) const CLEAN_RUN: Duration = Duration::from_secs(600);

/// Which suppressor the last frame went through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Used {
    Neither,
    Dfn3,
    Light,
}

/// What the processor does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Running {
    /// No frame since it was asked for something new.
    Starting = 0,
    /// Nothing: the preset isn't Strong.
    Bypass = 1,
    Dfn3 = 2,
    /// RNNoise, standing in for DFN3.
    Rnnoise = 3,
    /// Too slow even for RNNoise, or a capture format it can't take: the audio passes,
    /// and libwebrtc's own suppressor should take over.
    GaveUp = 4,
}

impl Running {
    fn from_u8(n: u8) -> Running {
        match n {
            1 => Running::Bypass,
            2 => Running::Dfn3,
            3 => Running::Rnnoise,
            4 => Running::GaveUp,
            _ => Running::Starting,
        }
    }
}

/// What the processor runs and, while that's a fallback, why: in one byte, so the call
/// never reads one without the other (running in the low four bits, the reason above).
fn pack(running: Running, why: Option<NoiseFallback>) -> u8 {
    let why = match why {
        None => 0,
        Some(NoiseFallback::TooSlow) => 1,
        Some(NoiseFallback::LowRateMicrophone) => 2,
        Some(NoiseFallback::Unavailable) => 3,
    };
    running as u8 | why << 4
}

fn unpack(n: u8) -> (Running, Option<NoiseFallback>) {
    let why = match n >> 4 {
        1 => Some(NoiseFallback::TooSlow),
        2 => Some(NoiseFallback::LowRateMicrophone),
        3 => Some(NoiseFallback::Unavailable),
        _ => None,
    };
    (Running::from_u8(n & 0x0f), why)
}

/// How loud you are at a microphone, as it goes between the two threads: which microphone
/// it's about, counted, and the level if there's one. In one number, so that a level
/// learned at the last microphone is never taken for this one's.
fn pack_level(microphone: u32, level: Option<VoiceLevel>) -> u32 {
    let level = level.map_or(NO_LEVEL, |l| u32::from(l.db().unsigned_abs()));
    microphone << 8 | level
}

fn unpack_level(n: u32) -> (u32, Option<VoiceLevel>) {
    let level = u8::try_from(n & 0xff)
        .ok()
        .and_then(|db| i8::try_from(db).ok());
    (n >> 8, level.map(|db| VoiceLevel::new(-db)))
}

/// Past any level: they're 0 to -60 dBFS.
const NO_LEVEL: u32 = 0xff;
/// Its place when what was known of your level was forgotten.
const FORGOTTEN: u32 = 0xfe;
/// No line under which it's silent.
const NO_LINE: i16 = i16::MIN;

/// Between the call and its processor.
struct Shared {
    /// Whether Strong's suppressor should run.
    wanted: AtomicBool,
    /// Counts the times it was asked for anew: each is a fresh chance after a fallback.
    asked: AtomicU32,
    /// What runs, and why while it's a fallback ([`pack`]).
    running: AtomicU8,
    /// Counts the times DFN3 was tried again after a cool-down ([`COOL_DOWN`]).
    retries: AtomicU32,
    /// DFN3, loaded off the audio thread, waiting to be picked up.
    offer: Mutex<Option<Offloaded>>,
    /// Where DFN3 is: a [`Model`].
    model: AtomicU8,
    /// What the processor and DFN3's hand-over time frames by.
    clock: SharedClock,
    /// What became of the frames handed to DFN3.
    frames: Counters,
    /// The line you set yourself, in dBFS, or [`NO_LINE`].
    silent_below: AtomicI16,
    /// The line panicked: silence goes out while there's one. The call clears it to have
    /// the processor try a fresh one.
    line_failed: AtomicBool,
    /// You talk, and the line lets none of it by.
    keeps_you_silent: AtomicBool,
    /// The microphone in use, and how loud you were known to be at it ([`pack_level`]).
    microphone: AtomicU32,
    /// How loud you turned out to be, and at which microphone.
    learned: AtomicU32,
}

/// Where DFN3 is, for a processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Model {
    NotLoaded = 0,
    Loading = 1,
    Offered = 2,
    Failed = 3,
}

/// How a call steers its [`CaptureNoise`]. Cheap to clone.
#[derive(Clone)]
pub(crate) struct NoiseControl(Arc<Shared>);

impl NoiseControl {
    /// Run Strong's suppressor (`true`) or let the audio pass.
    pub(crate) fn want(&self, ml: bool) {
        let was = self.0.wanted.swap(ml, Ordering::SeqCst);
        if ml && !was {
            self.0.asked.fetch_add(1, Ordering::SeqCst);
        }
        if was != ml {
            self.0
                .running
                .store(pack(Running::Starting, None), Ordering::SeqCst);
        }
    }

    /// Loads DFN3 on a thread of its own and hands it to the processor, unless that
    /// was done already. Meanwhile the processor runs RNNoise, and reports
    /// [`Running::Starting`]. Returns at once.
    pub(crate) fn load_dfn3(&self) {
        self.load(|| Ok(Box::new(Dfn3::load()?)));
    }

    /// [`Self::load_dfn3`], with the model made by `make`.
    pub(super) fn load<F>(&self, make: F)
    where
        F: FnOnce() -> Result<Box<dyn Suppressor>, String> + Send + 'static,
    {
        let claimed = self.0.model.compare_exchange(
            Model::NotLoaded as u8,
            Model::Loading as u8,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        if claimed.is_err() {
            return;
        }
        let control = self.clone();
        let loading = thread::Builder::new()
            .name("yapp-noise-load".into())
            .spawn(move || {
                let started = Offloaded::start(control.0.clock.clone(), make);
                control.offer_dfn3(started);
            });
        if let Err(e) = loading {
            self.offer_dfn3(Err(format!("starting a thread to load it: {e}")));
        }
    }

    /// Hands DFN3 (started on its thread) to the processor, which picks it up at its
    /// next frame. A model that didn't load leaves RNNoise in its place.
    pub(crate) fn offer_dfn3(&self, dfn3: Result<Offloaded, String>) {
        match dfn3 {
            Ok(dfn3) => {
                *self.0.offer.lock().unwrap_or_else(|p| p.into_inner()) = Some(dfn3);
                self.0.model.store(Model::Offered as u8, Ordering::SeqCst);
            }
            Err(e) => {
                tracing::warn!(error = %e, "DeepFilterNet3 didn't load; RNNoise stands in");
                self.0.model.store(Model::Failed as u8, Ordering::SeqCst);
            }
        }
    }

    /// Send silence under this, in dBFS, or decide by itself. Whether that's news.
    pub(crate) fn silent_below(&self, db: Option<i8>) -> bool {
        let line = db.map_or(NO_LINE, i16::from);
        let moved = self.0.silent_below.swap(line, Ordering::SeqCst) != line;
        if moved {
            self.0.keeps_you_silent.store(false, Ordering::SeqCst);
        }
        moved
    }

    /// Whether nothing goes out because the line itself failed.
    pub(crate) fn is_silenced(&self) -> bool {
        self.0.line_failed.load(Ordering::SeqCst)
            && self.0.silent_below.load(Ordering::SeqCst) != NO_LINE
    }

    /// Whether you talk, for some seconds now, and the line you set lets none of it by.
    pub(crate) fn keeps_you_silent(&self) -> bool {
        self.0.keeps_you_silent.load(Ordering::SeqCst)
    }

    /// Give a line that failed another chance.
    pub(crate) fn try_the_line_again(&self) {
        self.0.line_failed.store(false, Ordering::SeqCst);
    }

    /// Another microphone from now on, at which you're usually this loud, if known.
    pub(crate) fn new_microphone(&self, level: Option<VoiceLevel>) {
        let next = |n| Some(pack_level(unpack_level(n).0.wrapping_add(1), level));
        let _ = (self.0.microphone).try_update(Ordering::SeqCst, Ordering::SeqCst, next);
    }

    /// How loud you are at the microphone in use, once that was learned at it.
    pub(crate) fn learned(&self) -> Option<VoiceLevel> {
        let (microphone, level) = unpack_level(self.0.learned.load(Ordering::SeqCst));
        let (now, _) = unpack_level(self.0.microphone.load(Ordering::SeqCst));
        level.filter(|_| microphone == now)
    }

    /// Whether what was known of it at this microphone is forgotten.
    pub(crate) fn has_forgotten(&self) -> bool {
        let learned = self.0.learned.load(Ordering::SeqCst);
        let (now, _) = unpack_level(self.0.microphone.load(Ordering::SeqCst));
        learned == now << 8 | FORGOTTEN
    }

    /// What runs. The call reads it with why ([`Self::running_and_why`]); tests alone.
    #[cfg(test)]
    pub(crate) fn running(&self) -> Running {
        self.running_and_why().0
    }

    /// What runs and, while that's a fallback (RNNoise standing in for DFN3, or the
    /// processor given up), why: read together.
    pub(crate) fn running_and_why(&self) -> (Running, Option<NoiseFallback>) {
        unpack(self.0.running.load(Ordering::SeqCst))
    }

    /// The processor's clock: the system's, except in tests.
    pub(crate) fn now(&self) -> Instant {
        self.0.clock.now()
    }

    /// How many times DFN3 was tried again after falling back for being too slow.
    pub(crate) fn retries(&self) -> u32 {
        self.0.retries.load(Ordering::SeqCst)
    }

    /// What became of the frames handed to DFN3 so far: late, in a burst, stood in for.
    pub(crate) fn frames(&self) -> FrameCounts {
        self.0.frames.read()
    }
}

pub(crate) struct CaptureNoise {
    shared: Arc<Shared>,
    /// RNNoise, unless a test put another in.
    light: Box<dyn Suppressor + Send>,
    dfn3: Option<Offloaded>,
    /// Last in every preset's chain (device calls; see the module above).
    near: Option<Near>,
    /// It panicked: off for good, whatever the suppressors do.
    near_broken: bool,
    /// The line you set, last of all. Not a part of `near`: it holds when that fails.
    line: Line,
    /// It panicked, and wasn't started afresh yet.
    line_broken: bool,
    /// [`Shared::microphone`] as last seen.
    microphone: u32,
    dfn3_budget: Budget,
    rnnoise_budget: Budget,
    /// Too slow this time round; reset when Strong is asked for again, or tried again
    /// after a cool-down.
    dfn3_too_slow: bool,
    /// Too slow even for RNNoise (or a format it can't take, with `unsupported`); reset
    /// as `dfn3_too_slow` is.
    gave_up: bool,
    /// When a suppressor too slow for the machine gets another chance, and how long the
    /// next fallback waits for one.
    retry_at: Option<Instant>,
    cool_down: Duration,
    /// Since when DFN3 has run without falling back ([`CLEAN_RUN`]).
    clean_since: Option<Instant>,
    /// A suppressor panicked: none runs again, as their state can't be trusted.
    broken: bool,
    used: Used,
    last_frame: Option<Instant>,
    /// Frames of nothing at all until now.
    shut: u32,
    /// [`Shared::asked`] as last seen.
    asked: u32,
    /// The capture's rate, and the resamplers to and from 48 kHz when it isn't that.
    rate: u32,
    resamplers: Option<(Resampler, Resampler)>,
    /// The format can't be processed.
    unsupported: bool,
    /// The frame as captured, put back if processing it panics.
    captured: Vec<f32>,
    /// A 48 kHz frame, its result, and channel 0's result for other channels.
    frame: Vec<f32>,
    processed: Vec<f32>,
    first_channel: Vec<f32>,
}

impl CaptureNoise {
    /// A processor and its control. `volume`: turn the voice up, whatever the preset, by
    /// at most this many dB, and with Strong the people around it down. None for a
    /// headless call, which sends its audio as it is.
    pub(crate) fn new(volume: Option<f32>) -> (CaptureNoise, NoiseControl) {
        CaptureNoise::with_clock(volume, clock::system())
    }

    /// [`Self::new`], timing frames by `clock`: whether one is over its budget, and a gap
    /// in capture. DFN3's hand-over goes by the same clock when the control loads it;
    /// one [offered](NoiseControl::offer_dfn3) should have been started with it too.
    pub(crate) fn with_clock(
        volume: Option<f32>,
        clock: SharedClock,
    ) -> (CaptureNoise, NoiseControl) {
        let shared = Arc::new(Shared {
            wanted: AtomicBool::new(false),
            asked: AtomicU32::new(0),
            running: AtomicU8::new(pack(Running::Starting, None)),
            retries: AtomicU32::new(0),
            offer: Mutex::new(None),
            model: AtomicU8::new(Model::NotLoaded as u8),
            clock,
            frames: Counters::default(),
            silent_below: AtomicI16::new(NO_LINE),
            line_failed: AtomicBool::new(false),
            keeps_you_silent: AtomicBool::new(false),
            microphone: AtomicU32::new(pack_level(0, None)),
            learned: AtomicU32::new(pack_level(0, None)),
        });
        let mut processor = CaptureNoise {
            shared: shared.clone(),
            light: Box::new(Rnnoise::new()),
            dfn3: None,
            near: volume.map(Near::new),
            near_broken: false,
            line: Line::default(),
            line_broken: false,
            microphone: pack_level(0, None),
            dfn3_budget: Budget::default(),
            rnnoise_budget: Budget::default(),
            dfn3_too_slow: false,
            gave_up: false,
            retry_at: None,
            cool_down: COOL_DOWN,
            clean_since: None,
            broken: false,
            used: Used::Neither,
            last_frame: None,
            shut: 0,
            asked: 0,
            rate: RATE,
            resamplers: None,
            unsupported: false,
            captured: vec![0.0; FRAME],
            frame: vec![0.0; FRAME],
            processed: vec![0.0; FRAME],
            first_channel: vec![0.0; FRAME],
        };
        processor.configure(RATE);
        (processor, NoiseControl(shared))
    }

    /// Whether DFN3's thread has room for the next frame: it worked through what queued
    /// up while it was stuck. True without DFN3.
    #[cfg(test)]
    pub(crate) fn dfn3_has_room(&self) -> bool {
        self.dfn3
            .as_ref()
            .is_none_or(super::offload::Offloaded::has_room)
    }

    /// With `light` in RNNoise's place.
    #[cfg(test)]
    pub(crate) fn with_light(mut self, light: Box<dyn Suppressor + Send>) -> CaptureNoise {
        self.light = light;
        self
    }

    /// With `near` in its own's place.
    #[cfg(test)]
    pub(crate) fn with_near(mut self, near: Near) -> CaptureNoise {
        self.near = Some(near);
        self
    }

    /// With `line` in its own's place.
    #[cfg(test)]
    pub(super) fn with_line(mut self, line: Line) -> CaptureNoise {
        self.line = line;
        self
    }

    /// With a line set, the loudest of the last frame as it judged it, from 0 to 1: what a
    /// meter with that line on it should show.
    pub(crate) fn judged_by_the_line(&self) -> Option<f32> {
        self.silent_below()?;
        Some(if self.line_broken {
            0.0
        } else {
            self.line.heard() / 32_768.0
        })
    }

    /// The line you set, in dBFS.
    fn silent_below(&self) -> Option<i8> {
        i8::try_from(self.shared.silent_below.load(Ordering::SeqCst)).ok()
    }

    /// The capture is at `rate` from now on. Allocates: not per frame.
    fn configure(&mut self, rate: u32) {
        self.rate = rate;
        self.run_near(|near, _| near.configure(rate));
        self.resamplers = None;
        self.unsupported = false;
        if rate != RATE {
            match (Resampler::new(rate, RATE), Resampler::new(RATE, rate)) {
                (Some(up), Some(down)) => self.resamplers = Some((up, down)),
                _ => self.unsupported = true,
            }
        }
        let frame = (rate / 100) as usize;
        self.first_channel = vec![0.0; frame];
        self.captured = vec![0.0; frame];
        // A new format starts afresh.
        self.used = Used::Neither;
    }

    /// Processes one 10 ms mono frame at the capture's rate, scaled as 16-bit PCM, in
    /// place. Real-time safe.
    ///
    /// A panic in here (a bug) is caught, and stops only the part it was in. In a
    /// suppressor: the frame goes on as captured, and from then on the processor reports
    /// [`Running::GaveUp`], so the call hands noise suppression back to libwebrtc
    /// (Standard) rather than send the microphone unsuppressed while it says Strong. The
    /// volume goes on, so a quiet voice stays as loud. In [`Near`]: audio goes out without
    /// it from then on, and suppression goes on. In the line you set: silence goes out,
    /// while there's one, as what it keeps back must not.
    pub(crate) fn process_frame(&mut self, samples: &mut [f32]) {
        let keep = self.captured.len() == samples.len();
        if keep {
            self.captured.copy_from_slice(samples);
        }
        let now = self.shared.clock.now();
        let last = self.last_frame.replace(now);
        let gap = last.is_some_and(|last| now.duration_since(last) > GAP);
        if self.opens(gap, samples) {
            self.run_near(|near, _| near.opened());
            self.run_line(Line::begin_anew);
        }
        let suppressed = panic::catch_unwind(AssertUnwindSafe(|| self.suppress(samples, now, gap)));
        let running = suppressed.unwrap_or_else(|_| {
            self.broken();
            if keep {
                samples.copy_from_slice(&self.captured);
            }
            Running::GaveUp
        });
        let below = self.silent_below();
        // Before the volume: the line means the same however far you're turned up.
        self.run_line(|line| line.judge(below, samples));
        // The same on every preset's result: it keeps what it learned of a voice when the
        // preset changes or falls back, so nothing jumps.
        if keep {
            self.near(samples, below.is_none());
        }
        let may_be_you =
            keep && !self.near_broken && self.near.as_ref().is_some_and(Near::may_be_you);
        self.run_line(|line| {
            if may_be_you {
                line.is_voice();
            }
            line.hold(samples);
        });
        let silent = below.is_some() && self.line.keeps_you_silent();
        self.shared.keeps_you_silent.store(silent, Ordering::SeqCst);
        if self.line_broken && below.is_some() {
            samples.fill(0.0);
        }
        let why = self.why(running);
        self.shared
            .running
            .store(pack(running, why), Ordering::SeqCst);
    }

    /// Whether the microphone opens with these `samples`: capture stopped until now, or
    /// gave nothing at all.
    fn opens(&mut self, gap: bool, samples: &[f32]) -> bool {
        if samples.iter().all(|s| *s == 0.0) {
            self.shut = self.shut.saturating_add(1);
            return gap;
        }
        std::mem::take(&mut self.shut) >= SHUT || gap
    }

    /// Why `running` isn't what was asked for, if it's a fallback.
    fn why(&self, running: Running) -> Option<NoiseFallback> {
        match running {
            Running::Rnnoise if self.dfn3_too_slow => Some(NoiseFallback::TooSlow),
            Running::Rnnoise if self.resamplers.is_some() => Some(NoiseFallback::LowRateMicrophone),
            // No model: it didn't load.
            Running::Rnnoise => Some(NoiseFallback::Unavailable),
            Running::GaveUp if self.gave_up && !self.broken => Some(NoiseFallback::TooSlow),
            Running::GaveUp => Some(NoiseFallback::Unavailable),
            Running::Starting | Running::Bypass | Running::Dfn3 => None,
        }
    }

    /// A suppressor turned out too slow at `now`: another chance after the cool-down,
    /// unless one is already coming.
    fn too_slow(&mut self, now: Instant) {
        self.clean_since = None;
        if self.retry_at.is_none() {
            self.retry_at = Some(now + self.cool_down);
            self.cool_down = (self.cool_down * 2).min(COOL_DOWN_MAX);
        }
    }

    /// Each suppressor too slow for the machine gets another chance.
    fn another_chance(&mut self) {
        self.dfn3_too_slow = false;
        self.gave_up = false;
        self.dfn3_budget = Budget::default();
        self.rnnoise_budget = Budget::default();
    }

    fn broken(&mut self) {
        tracing::error!("noise suppression panicked; libwebrtc's suppressor takes over");
        self.broken = true;
    }

    /// Runs `with` on the line you set. Once it panicked it doesn't run until the call has
    /// it tried again ([`NoiseControl::try_the_line_again`]).
    fn run_line(&mut self, with: impl FnOnce(&mut Line)) {
        if self.line_broken {
            if self.shared.line_failed.load(Ordering::SeqCst) {
                return;
            }
            self.line = Line::default();
            self.line_broken = false;
        }
        if panic::catch_unwind(AssertUnwindSafe(|| with(&mut self.line))).is_err() {
            tracing::error!("the input sensitivity panicked; silence goes out in its place");
            self.line_broken = true;
            self.shared.line_failed.store(true, Ordering::SeqCst);
        }
    }

    /// The volume, and the people around you if they're to be `turned_down`, on the frame
    /// `samples` became.
    fn near(&mut self, samples: &mut [f32], turned_down: bool) {
        let microphone = self.shared.microphone.load(Ordering::SeqCst);
        if microphone != self.microphone {
            self.microphone = microphone;
            let (_, level) = unpack_level(microphone);
            self.run_near(|near, _| near.new_microphone(level));
        }
        let strong = self.shared.wanted.load(Ordering::SeqCst);
        let how = How {
            strong,
            only_you: strong && turned_down,
            late: match self.used {
                Used::Dfn3 => Some(super::dfn3::DELAY),
                Used::Light if self.resamplers.is_none() => Some(self.light.delay()),
                Used::Light | Used::Neither => None,
            },
        };
        self.run_near(|near, heard| near.process(heard, samples, how));
        let level = self.near.as_ref().and_then(Near::level);
        let level = level.map(|db| VoiceLevel::new(db.round() as i8));
        let forgotten = self.near.as_ref().is_some_and(Near::has_forgotten);
        let learned = match forgotten {
            true => microphone & !0xff | FORGOTTEN,
            false => pack_level(unpack_level(microphone).0, level),
        };
        self.shared.learned.store(learned, Ordering::SeqCst);
    }

    /// Runs `with` on [`Near`] and the frame as captured, if there is one and it hasn't
    /// panicked.
    fn run_near(&mut self, with: impl FnOnce(&mut Near, &[f32])) {
        if self.near_broken {
            return;
        }
        if let Some(near) = &mut self.near
            && panic::catch_unwind(AssertUnwindSafe(|| with(near, &self.captured))).is_err()
        {
            tracing::error!("the volume panicked; the microphone goes out without it");
            self.near_broken = true;
        }
    }

    /// Strong's part: DFN3 or what stands in for it, or nothing. It's `now`, and there was
    /// a `gap` before this frame or not.
    fn suppress(&mut self, samples: &mut [f32], now: Instant, gap: bool) -> Running {
        let wanted = self.shared.wanted.load(Ordering::SeqCst);
        let asked = self.shared.asked.load(Ordering::SeqCst);
        if asked != self.asked {
            // Asked for anew: give each suppressor another chance.
            self.asked = asked;
            self.retry_at = None;
            self.cool_down = COOL_DOWN;
            self.another_chance();
        }
        if gap {
            self.used = Used::Neither;
        }
        if !wanted {
            self.used = Used::Neither;
            return Running::Bypass;
        }
        if self.retry_at.is_some_and(|at| now >= at) {
            // The cool-down is over: DFN3 again (a fresh start, as after any pause).
            self.retry_at = None;
            self.another_chance();
            self.shared.retries.fetch_add(1, Ordering::SeqCst);
        }
        if self.broken
            || self.gave_up
            || self.unsupported
            || samples.len() != (self.rate / 100) as usize
        {
            self.used = Used::Neither;
            return Running::GaveUp;
        }
        if self.dfn3.is_none()
            && let Ok(mut offer) = self.shared.offer.try_lock()
        {
            self.dfn3 = offer.take();
        }
        match &mut self.dfn3 {
            Some(dfn3) if !self.dfn3_too_slow && self.resamplers.is_none() => {
                if self.used != Used::Dfn3 {
                    // Running again after a pause, a fallback or a gap: nothing from
                    // before may come out.
                    dfn3.restart();
                    self.used = Used::Dfn3;
                }
                let handed = dfn3.process(samples, &mut self.processed);
                samples.copy_from_slice(&self.processed);
                self.shared.frames.note(handed);
                // A missed frame in a burst isn't the model's fault: it had no time.
                if self.dfn3_budget.record(handed.timely == Timely::Late) {
                    self.dfn3_too_slow = true;
                    self.too_slow(now);
                } else {
                    let since = *self.clean_since.get_or_insert(now);
                    if now.duration_since(since) >= CLEAN_RUN {
                        self.cool_down = COOL_DOWN;
                    }
                }
                Running::Dfn3
            }
            _ => {
                let started = self.shared.clock.now();
                if self.used != Used::Light {
                    self.light.reset();
                    if let Some((up, down)) = &mut self.resamplers {
                        up.reset();
                        down.reset();
                    }
                    self.used = Used::Light;
                }
                match &mut self.resamplers {
                    None => {
                        self.light.process(samples, &mut self.processed);
                        samples.copy_from_slice(&self.processed);
                    }
                    Some((up, down)) => {
                        up.process(samples, &mut self.frame);
                        self.light.process(&self.frame, &mut self.processed);
                        down.process(&self.processed, samples);
                    }
                }
                let took = self.shared.clock.now().duration_since(started);
                if self.rnnoise_budget.record(took > RNNOISE_BUDGET) {
                    self.gave_up = true;
                    self.too_slow(now);
                }
                let loading = self.shared.model.load(Ordering::SeqCst) == Model::Loading as u8;
                if loading && self.dfn3.is_none() && self.resamplers.is_none() {
                    // Standing in for a moment, until DFN3 is here.
                    Running::Starting
                } else {
                    Running::Rnnoise
                }
            }
        }
    }
}

impl CaptureProcessor for CaptureNoise {
    fn initialize(&mut self, sample_rate_hz: i32, _num_channels: i32) {
        let rate = u32::try_from(sample_rate_hz).unwrap_or(0);
        if panic::catch_unwind(AssertUnwindSafe(|| self.configure(rate))).is_err() {
            self.broken();
        }
    }

    /// Channel 0 is processed; any other gets its result (libwebrtc mixes capture to
    /// mono unless told otherwise, so there rarely is one).
    fn process(&mut self, channel: usize, samples: &mut [f32]) {
        if channel == 0 {
            self.process_frame(samples);
            if self.first_channel.len() == samples.len() {
                self.first_channel.copy_from_slice(samples);
            }
        } else if self.first_channel.len() == samples.len() {
            samples.copy_from_slice(&self.first_channel);
        } else if self.silent_below().is_some() {
            // It would pass the line by.
            samples.fill(0.0);
        }
    }
}
