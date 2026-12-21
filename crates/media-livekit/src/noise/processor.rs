//! The capture processor: Strong's suppressor and gain, on each 10 ms frame the
//! microphone captured, and its fallbacks (see the module above).
//!
//! [`CaptureNoise`] lives where the audio is (libwebrtc's capture thread, or a headless
//! call's sender); [`NoiseControl`] is how the call steers it and reads what it does.
//! They share only atomics, a clock, and a slot the model is handed over in: the audio
//! thread never blocks on the control side (it only ever `try_lock`s the slot), and
//! never frees anything big (an unused model stays until the processor is dropped).

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use livekit::webrtc::native::capture_processing::CaptureProcessor;

use super::budget::Budget;
use super::clock::{self, Clock, SharedClock};
use super::dfn3::Dfn3;
use super::frames::{Counters, FrameCounts};
use super::gain::Gain;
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

/// Between the call and its processor.
struct Shared {
    /// Whether Strong's suppressor should run.
    wanted: AtomicBool,
    /// Counts the times it was asked for anew: each is a fresh chance after a fallback.
    asked: AtomicU32,
    running: AtomicU8,
    /// DFN3, loaded off the audio thread, waiting to be picked up.
    offer: Mutex<Option<Offloaded>>,
    /// Where DFN3 is: a [`Model`].
    model: AtomicU8,
    /// What the processor and DFN3's hand-over time frames by.
    clock: SharedClock,
    /// What became of the frames handed to DFN3.
    frames: Counters,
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
                .store(Running::Starting as u8, Ordering::SeqCst);
        }
    }

    /// Loads DFN3 on a thread of its own and hands it to the processor, unless that
    /// was done already. Meanwhile the processor runs RNNoise, and reports
    /// [`Running::Starting`]. Returns at once. A model loaded ahead of the call
    /// ([`super::preload`]) is taken instead, when this processor goes by the system's
    /// clock as that one does: claimed here, before the connect returns and what got it
    /// ready is let go, and taken on the loading thread.
    pub(crate) fn load_dfn3(&self) {
        // Dropped at once if it was loaded already, and the model with it unless held.
        let preloaded = self.0.clock.is_system().then(super::preload::claim);
        self.start_loading(move |clock| {
            if let Some(dfn3) = preloaded.and_then(|claim| claim.take()) {
                return Ok(dfn3);
            }
            Offloaded::start(clock, || Ok(Box::new(Dfn3::load()?)))
        });
    }

    /// [`Self::load_dfn3`], with the model made by `make`.
    #[cfg(test)]
    pub(super) fn load<F>(&self, make: F)
    where
        F: FnOnce() -> Result<Box<dyn Suppressor>, String> + Send + 'static,
    {
        self.start_loading(move |clock| Offloaded::start(clock, make));
    }

    /// Unless that was done already, starts DFN3 on its thread with `start` (on a thread
    /// of its own, given the processor's clock) and offers it to the processor.
    fn start_loading<F>(&self, start: F)
    where
        F: FnOnce(SharedClock) -> Result<Offloaded, String> + Send + 'static,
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
                let started = start(control.0.clock.clone());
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

    pub(crate) fn running(&self) -> Running {
        Running::from_u8(self.0.running.load(Ordering::SeqCst))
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
    /// Gain control after the suppressor (device calls; see the module above).
    gain: Option<Gain>,
    dfn3_budget: Budget,
    rnnoise_budget: Budget,
    /// Too slow this time round; reset when Strong is asked for again.
    dfn3_too_slow: bool,
    gave_up: bool,
    /// It panicked: for good, as its state can't be trusted.
    broken: bool,
    used: Used,
    last_frame: Option<Instant>,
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
    /// A processor and its control. `gain`: level the audio after suppressing (device
    /// calls, whose own gain control Strong turns off).
    pub(crate) fn new(gain: bool) -> (CaptureNoise, NoiseControl) {
        CaptureNoise::with_clock(gain, clock::system())
    }

    /// [`Self::new`], timing frames by `clock`: whether one is over its budget, and a gap
    /// in capture. DFN3's hand-over goes by the same clock when the control loads it;
    /// one [offered](NoiseControl::offer_dfn3) should have been started with it too.
    pub(crate) fn with_clock(gain: bool, clock: SharedClock) -> (CaptureNoise, NoiseControl) {
        let shared = Arc::new(Shared {
            wanted: AtomicBool::new(false),
            asked: AtomicU32::new(0),
            running: AtomicU8::new(Running::Starting as u8),
            offer: Mutex::new(None),
            model: AtomicU8::new(Model::NotLoaded as u8),
            clock,
            frames: Counters::default(),
        });
        let mut processor = CaptureNoise {
            shared: shared.clone(),
            light: Box::new(Rnnoise::new()),
            dfn3: None,
            gain: gain.then(Gain::new),
            dfn3_budget: Budget::default(),
            rnnoise_budget: Budget::default(),
            dfn3_too_slow: false,
            gave_up: false,
            broken: false,
            used: Used::Neither,
            last_frame: None,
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

    /// With `light` in RNNoise's place.
    #[cfg(test)]
    pub(crate) fn with_light(mut self, light: Box<dyn Suppressor + Send>) -> CaptureNoise {
        self.light = light;
        self
    }

    /// The capture is at `rate` from now on. Allocates: not per frame.
    fn configure(&mut self, rate: u32) {
        self.rate = rate;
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
    /// A panic in here (a bug) is caught: the frame goes out as captured, and from then
    /// on the processor reports [`Running::GaveUp`], so the call hands noise
    /// suppression and gain control back to libwebrtc (Standard) rather than send the
    /// microphone unprocessed while it says Strong.
    pub(crate) fn process_frame(&mut self, samples: &mut [f32]) {
        let keep = self.captured.len() == samples.len();
        if keep {
            self.captured.copy_from_slice(samples);
        }
        let ran = panic::catch_unwind(AssertUnwindSafe(|| self.run(samples)));
        let running = ran.unwrap_or_else(|_| {
            self.broken();
            if keep {
                samples.copy_from_slice(&self.captured);
            }
            Running::GaveUp
        });
        self.shared.running.store(running as u8, Ordering::SeqCst);
    }

    fn broken(&mut self) {
        tracing::error!("noise suppression panicked; libwebrtc's suppressor takes over");
        self.broken = true;
    }

    fn run(&mut self, samples: &mut [f32]) -> Running {
        let wanted = self.shared.wanted.load(Ordering::SeqCst);
        let asked = self.shared.asked.load(Ordering::SeqCst);
        if asked != self.asked {
            // Asked for anew: give each suppressor another chance.
            self.asked = asked;
            self.dfn3_too_slow = false;
            self.gave_up = false;
            self.dfn3_budget = Budget::default();
            self.rnnoise_budget = Budget::default();
        }
        let now = self.shared.clock.now();
        let gap = self
            .last_frame
            .replace(now)
            .is_some_and(|last| now.duration_since(last) > GAP);
        if gap {
            self.used = Used::Neither;
        }
        if !wanted {
            self.used = Used::Neither;
            return Running::Bypass;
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
        let running = match &mut self.dfn3 {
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
                }
                let loading = self.shared.model.load(Ordering::SeqCst) == Model::Loading as u8;
                if loading && self.dfn3.is_none() && self.resamplers.is_none() {
                    // Standing in for a moment, until DFN3 is here.
                    Running::Starting
                } else {
                    Running::Rnnoise
                }
            }
        };
        if let Some(gain) = &mut self.gain {
            gain.process(samples, self.rate);
        }
        running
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
        }
    }
}
