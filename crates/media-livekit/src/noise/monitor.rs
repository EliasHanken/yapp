//! Hearing yourself as a call sends you: "Test my mic" (issue #110).
//!
//! In a call the microphone goes through libwebrtc's device module: its audio
//! processing (its own suppressor, as the preset's [`Chain`] says),
//! then our [`CaptureNoise`] in that processing's capture hook. That module can't be
//! listened to outside a room, so the monitor runs the same chain on the microphone
//! itself:
//! - libwebrtc's audio processing, switched by the same [`Chain`] a call sets on its
//!   track. One module per setting is made up front, so the audio thread never makes
//!   one. Echo cancellation is left out: it needs the far end a call has, and with
//!   headphones there's no echo to cancel.
//! - the call's own [`CaptureNoise`], steered by the call's own [`CallNoise`]: the same
//!   suppressors, fallbacks and volume, switched live as you pick another preset. It
//!   starts from how loud you're known to be at this microphone, and learns it as a call
//!   does ([`Monitor::learned`]).
//!
//! Three parts: a [`Monitor`] steers (from any thread); a [`MonitorFeed`] runs the chain
//! on what the microphone hears (on its audio thread); a [`MonitorPlayback`] plays the
//! result (on the speakers' audio thread). A lock-free queue sits between the two
//! audio threads. Playback keeps it short ([`MAX_BEHIND_MS`]), so you hear yourself
//! about when you speak: a monitor, not an echo. Neither audio side allocates or locks.
//!
//! [`meter`] is the same chain without speakers: the Voice page's level meter, which
//! shows what others would hear (issue #150).
//!
//! The added delay is: up to a frame (10 ms) gathered before the chain runs, the
//! chain's own, and the queue. Strong's own is 30 ms, DFN3's, which a call adds too.
//! `the_added_delay_stays_low` measures it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use livekit::webrtc::native::apm::AudioProcessingModule;
use livekit::webrtc::native::capture_processing::CaptureProcessor as _;
use tokio::sync::mpsc::UnboundedReceiver;
use yapp_client_core::call::{
    CallEvent, CallEvents, MicrophoneState, NoiseSuppression, VoiceLevel, VoiceSetup,
};

use super::resample::Resampler;
use super::{CallNoise, CaptureNoise, Chain, IN_A_CALL, NoiseControl, RECORDED, SetChain};

/// The most the speakers may lag behind the microphone, beyond what they're playing
/// now. Older audio is skipped. It's two frames: the microphone hands over a frame or
/// so at a time, so less would skip audio that's merely in flight.
const MAX_BEHIND_MS: u32 = 20;

/// How much the queue between the two audio threads holds: a second.
const QUEUE_MS: u32 = 1_000;

/// libwebrtc's processing takes and gives 16-bit PCM; ours works on it scaled as such.
const PCM: f32 = 32_768.0;

/// Steers a monitor: the preset it runs, how loud it plays, and what you hear.
pub struct Monitor {
    noise: CallNoise,
    events: UnboundedReceiver<CallEvent>,
    hearing: NoiseSuppression,
    learned: Option<VoiceLevel>,
    /// The line you set failed, and silence comes out.
    silenced: bool,
    /// The playback's volume, as `f32` bits.
    volume: Arc<AtomicU32>,
}

/// The microphone's side of a monitor: the call's chain, on what it hears.
pub struct MonitorFeed {
    /// libwebrtc's processing for each of its settings, by [`stage_of`].
    stages: Vec<AudioProcessingModule>,
    /// Which of `stages` runs: set as the call's [`CallNoise`] sets a chain.
    stage: Arc<AtomicU8>,
    processor: CaptureNoise,
    /// The frame being gathered, mono and PCM-scaled; `filled` samples so far.
    frame: Vec<f32>,
    filled: usize,
    pcm: Vec<i16>,
    /// From the microphone's rate to the speakers', when they differ, and its output.
    to_speakers: Option<Resampler>,
    resampled: Vec<f32>,
    queue: rtrb::Producer<f32>,
}

/// The speakers' side of a monitor.
pub struct MonitorPlayback {
    queue: rtrb::Consumer<f32>,
    volume: Arc<AtomicU32>,
    /// [`MAX_BEHIND_MS`] in samples at the speakers' rate.
    max_behind: usize,
}

/// A monitor for a microphone at `mic_rate` played on speakers at `speaker_rate` (both
/// multiples of 100), starting with `setup`. Refused if it can't turn one rate into the
/// other (see [`Resampler::new`]).
pub fn monitor(
    setup: impl Into<VoiceSetup>,
    mic_rate: u32,
    speaker_rate: u32,
) -> Result<(Monitor, MonitorFeed, MonitorPlayback), String> {
    build(
        setup.into(),
        mic_rate,
        speaker_rate,
        CaptureNoise::new(Some(IN_A_CALL)),
    )
}

/// [`monitor`] without speakers, for a recording: what the chain gives, at `rate`, for
/// whoever takes it from the queue. The queue holds a second; what comes while it's full
/// is dropped. It turns a voice up further than a call does ([`RECORDED`]).
pub(crate) fn monitor_queue(
    setup: VoiceSetup,
    mic_rate: u32,
    rate: u32,
) -> Result<(Monitor, MonitorFeed, rtrb::Consumer<f32>), String> {
    let (monitor, feed, playback) =
        build(setup, mic_rate, rate, CaptureNoise::new(Some(RECORDED)))?;
    Ok((monitor, feed, playback.queue))
}

fn build(
    setup: VoiceSetup,
    mic_rate: u32,
    speaker_rate: u32,
    (mut processor, control): (CaptureNoise, NoiseControl),
) -> Result<(Monitor, MonitorFeed, MonitorPlayback), String> {
    if mic_rate == 0 || !mic_rate.is_multiple_of(100) {
        return Err(format!("the microphone runs at {mic_rate} Hz"));
    }
    let to_speakers = match mic_rate == speaker_rate {
        true => None,
        false => Some(Resampler::new(mic_rate, speaker_rate).ok_or_else(|| {
            format!(
                "the microphone ({mic_rate} Hz) and speakers ({speaker_rate} Hz) run at rates \
                 that can't be joined"
            )
        })?),
    };
    let frame = (mic_rate / 100) as usize;
    let out_frame = (speaker_rate / 100) as usize;
    let mic_rate_i32 = i32::try_from(mic_rate).map_err(|e| e.to_string())?;
    processor.initialize(mic_rate_i32, 1);
    let (producer, consumer) = rtrb::RingBuffer::new((speaker_rate * QUEUE_MS / 1_000) as usize);
    let stage = Arc::new(AtomicU8::new(0));
    let set_chain: SetChain = Box::new({
        let stage = stage.clone();
        move |chain| stage.store(stage_of(chain), Ordering::SeqCst)
    });
    let (events, rx) = CallEvents::channel();
    let preset = setup.noise_suppression;
    let noise = CallNoise::new(control, set_chain, preset, events);
    noise.silent_below(setup.silent_below);
    noise.new_microphone(setup.level);
    let volume = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
    let stages = [false, true]
        .map(|noise_suppression| {
            // The high-pass filter is on in a call's processing too.
            let mut stage = AudioProcessingModule::new(false, false, true, noise_suppression);
            // Each sets itself up on its first frame: here, not on the audio thread.
            let _ = stage.process_stream(&mut vec![0; frame], mic_rate_i32, 1);
            stage
        })
        .into();
    let monitor = Monitor {
        noise,
        events: rx,
        hearing: preset,
        learned: None,
        silenced: false,
        volume: volume.clone(),
    };
    let feed = MonitorFeed {
        stages,
        stage,
        processor,
        frame: vec![0.0; frame],
        filled: 0,
        pcm: vec![0; frame],
        to_speakers,
        resampled: vec![0.0; out_frame],
        queue: producer,
    };
    let playback = MonitorPlayback {
        queue: consumer,
        volume,
        max_behind: (speaker_rate * MAX_BEHIND_MS / 1_000) as usize,
    };
    Ok((monitor, feed, playback))
}

/// The chain for a level meter alone: what a call would send from a microphone at
/// `mic_rate`, starting with `setup`, without speakers. The feed's
/// [`MonitorFeed::hear`] gives the level; what it would play is dropped.
pub fn meter(
    setup: impl Into<VoiceSetup>,
    mic_rate: u32,
) -> Result<(Monitor, MonitorFeed), String> {
    meter_from(setup.into(), mic_rate, CaptureNoise::new(Some(IN_A_CALL)))
}

fn meter_from(
    setup: VoiceSetup,
    mic_rate: u32,
    pair: (CaptureNoise, NoiseControl),
) -> Result<(Monitor, MonitorFeed), String> {
    // Nothing takes from the queue, so once full what comes out of the chain is dropped.
    let (monitor, feed, _nothing_plays) = build(setup, mic_rate, mic_rate, pair)?;
    Ok((monitor, feed))
}

impl Monitor {
    /// Run `preset` from now on, live.
    pub fn set_preset(&self, preset: NoiseSuppression) {
        self.noise.apply(preset);
    }

    /// Send silence under this, in dBFS, from now on, or decide by itself.
    pub fn silent_below(&self, db: Option<i8>) {
        self.noise.silent_below(db);
    }

    /// How loud you turned out to be at this microphone, if that's news since the last
    /// [`Self::tick`] that found it: worth keeping for the next call.
    pub fn learned(&mut self) -> Option<VoiceLevel> {
        self.learned.take()
    }

    /// Whether only silence comes out, as the line you set failed.
    pub fn is_silenced(&self) -> bool {
        self.silenced
    }

    /// Follows the chain as a call's watch does (a Strong that gave up hands over to
    /// libwebrtc's suppressor), and says what you hear now: Standard while Strong
    /// falls back. Call it every 100 ms or so.
    pub fn tick(&mut self) -> NoiseSuppression {
        self.noise.check();
        while let Ok(event) = self.events.try_recv() {
            match event {
                CallEvent::NoiseSuppression { running, .. } => self.hearing = running,
                CallEvent::VoiceLevel(Some(level)) => self.learned = Some(level),
                CallEvent::Microphone(state) => {
                    self.silenced = state != MicrophoneState::InTheCall;
                }
                _ => {}
            }
        }
        self.hearing
    }

    /// How loud it plays, from 0 (nothing) to 1 (as a call sends it).
    pub fn set_volume(&self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        self.volume.store(volume.to_bits(), Ordering::Relaxed);
    }
}

impl MonitorFeed {
    /// What the microphone heard: interleaved frames of `channels`, from -1 to 1. Each
    /// whole 10 ms goes through the chain and on to the speakers. Returns the loudest of
    /// what came out of the chain here, from 0 to 1 (0 if no frame was finished); with a
    /// line set, of what the line judges, so that a meter shows where to put it.
    /// Real-time safe.
    pub fn hear(&mut self, data: &[f32], channels: usize) -> f32 {
        let mut loudest: f32 = 0.0;
        for frame in data.chunks_exact(channels.max(1)) {
            let mono = frame.iter().sum::<f32>() / frame.len() as f32;
            self.frame[self.filled] = mono * PCM;
            self.filled += 1;
            if self.filled == self.frame.len() {
                self.filled = 0;
                loudest = loudest.max(self.run_chain());
            }
        }
        loudest
    }

    /// The gathered frame through the chain and into the queue; its peak, from 0 to 1,
    /// or with a line set that of what the line judged.
    fn run_chain(&mut self) -> f32 {
        let stage = usize::from(self.stage.load(Ordering::SeqCst)) % self.stages.len();
        for (p, s) in self.pcm.iter_mut().zip(&self.frame) {
            *p = s.round().clamp(-32_768.0, 32_767.0) as i16;
        }
        let rate = (self.frame.len() * 100) as i32;
        // A frame libwebrtc refuses goes on as it was.
        if self.stages[stage]
            .process_stream(&mut self.pcm, rate, 1)
            .is_ok()
        {
            for (s, p) in self.frame.iter_mut().zip(&self.pcm) {
                *s = f32::from(*p);
            }
        }
        self.processor.process_frame(&mut self.frame);
        let out = match &mut self.to_speakers {
            Some(resampler) => {
                resampler.process(&self.frame, &mut self.resampled);
                &self.resampled
            }
            None => &self.frame,
        };
        let mut peak: f32 = 0.0;
        for s in out {
            let s = s / PCM;
            peak = peak.max(s.abs());
            // Full: the speakers stopped taking it, and this is dropped.
            let _ = self.queue.push(s);
        }
        self.processor.judged_by_the_line().unwrap_or(peak).min(1.0)
    }
}

impl MonitorPlayback {
    /// Fills `out` (interleaved frames of `channels`) with what the microphone's side
    /// sent, the same on every channel. Skips what's older than [`MAX_BEHIND_MS`], and
    /// plays silence for what hasn't come. Real-time safe.
    pub fn play(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let frames = out.len() / channels;
        let late = self.queue.slots().saturating_sub(frames + self.max_behind);
        if late > 0
            && let Ok(old) = self.queue.read_chunk(late)
        {
            old.commit_all();
        }
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed));
        for frame in out.chunks_mut(channels) {
            let s = self.queue.pop().unwrap_or(0.0) * volume;
            frame.fill(s);
        }
    }
}

/// Which of the feed's processing stages a chain runs: by its suppressor (the model's
/// part and the gain are the processor's).
fn stage_of(chain: Chain) -> u8 {
    u8::from(chain.webrtc_noise_suppression)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::atomic::Ordering;

    use super::super::clock::TestClock;
    use super::super::gain_tests::{QUIET, sentence};
    use super::super::tests::{counting, db, fixture, lag_of, noise_only, offloaded_dfn3, power};
    use super::super::{CaptureNoise, FRAME, chain};
    use super::*;
    use NoiseSuppression::*;

    /// PCM-scaled audio, as the fixtures hold it, to the -1..1 a microphone gives.
    const SCALE: f32 = 32_768.0;

    /// A monitor at 48 kHz whose processor goes by a clock that stands still, with DFN3
    /// ready: what comes out is the model's on any machine.
    fn steady(preset: NoiseSuppression) -> (Monitor, MonitorFeed, MonitorPlayback) {
        let clock = TestClock::still();
        let (processor, control) = CaptureNoise::with_clock(Some(IN_A_CALL), clock.clone());
        control.offer_dfn3(Ok(offloaded_dfn3(clock)));
        build(preset.into(), 48_000, 48_000, (processor, control)).unwrap()
    }

    /// `audio` (PCM-scaled) through `feed` and out of `playback`, in blocks of `block`
    /// frames as a device's callbacks take them: a block heard, then a block played.
    /// `between(k)` runs before block `k` is heard. PCM-scaled out.
    fn listen(
        feed: &mut MonitorFeed,
        playback: &mut MonitorPlayback,
        audio: &[f32],
        block: usize,
        mut between: impl FnMut(usize),
    ) -> Vec<f32> {
        let mut out = Vec::with_capacity(audio.len());
        let mut played = vec![0.0; block];
        for (k, chunk) in audio.chunks(block).enumerate() {
            between(k);
            let heard: Vec<f32> = chunk.iter().map(|s| s / SCALE).collect();
            feed.hear(&heard, 1);
            let played = &mut played[..chunk.len()];
            playback.play(played, 1);
            out.extend(played.iter().map(|s| s * SCALE));
        }
        out
    }

    #[test]
    fn each_preset_runs_the_calls_own_chain_and_switches_live() {
        let (monitor, feed, _) = steady(Off);
        let stage = || feed.stage.load(Ordering::SeqCst);
        assert_eq!(stage(), stage_of(chain(Off)));
        monitor.set_preset(Standard);
        assert_eq!(stage(), stage_of(chain(Standard)));
        monitor.set_preset(Strong);
        assert_eq!(stage(), stage_of(chain(Strong)));
        assert_ne!(stage_of(chain(Off)), stage_of(chain(Standard)));
        assert_ne!(stage_of(chain(Standard)), stage_of(chain(Strong)));
        assert_eq!(
            stage_of(chain(Off)),
            stage_of(chain(Strong)),
            "the model runs in the processor"
        );
    }

    #[test]
    fn you_hear_strong_take_the_keyboard_out() {
        let (mut monitor, mut feed, mut playback) = steady(Strong);
        let noisy = fixture("keyboard-noisy.wav");
        let heard = listen(&mut feed, &mut playback, &noisy, 480, |_| {});
        assert_eq!(monitor.tick(), Strong);
        let quiet = noise_only(noisy.len());
        let removed = db(power(&noisy, &quiet) / power(&heard, &quiet));
        eprintln!("Strong through the monitor: {removed:.1} dB of noise removed");
        assert!(removed >= 20.0, "{removed:.1} dB");
    }

    #[test]
    fn switching_to_strong_while_listening_changes_what_you_hear_at_once() {
        let (monitor, mut feed, mut playback) = steady(Off);
        let noisy = fixture("keyboard-noisy.wav");
        // The fixture's first second is keyboard alone: Off for most of it, then Strong.
        let switch_at = 60;
        let heard = listen(&mut feed, &mut playback, &noisy, 480, |k| {
            if k == switch_at {
                monitor.set_preset(Strong);
            }
        });
        let (off, strong) = (
            FRAME * 20..FRAME * 55,
            noisy.len() - FRAME * 40..noisy.len(),
        );
        let (off, strong) = (power(&heard, &[off]), power(&heard, &[strong]));
        let taken_out = db(off / strong);
        eprintln!("switched to Strong: {taken_out:.1} dB quieter between words");
        assert!(taken_out >= 20.0, "{taken_out:.1} dB");
    }

    #[test]
    fn strong_given_up_falls_back_to_standards_chain_and_says_so() {
        // A rate the processor can't take (it gives up at the first frame).
        let clock = TestClock::still();
        let pair = CaptureNoise::with_clock(Some(IN_A_CALL), clock.clone());
        pair.1.offer_dfn3(Ok(offloaded_dfn3(clock)));
        let (mut monitor, mut feed, _) = build(Strong.into(), 47_900, 47_900, pair).unwrap();
        feed.hear(&[0.01; 479 * 2], 1);
        assert_eq!(monitor.tick(), Standard, "what you hear is Standard");
        assert_eq!(
            feed.stage.load(Ordering::SeqCst),
            stage_of(chain(Standard)),
            "libwebrtc's suppressor takes over, as in a call"
        );
    }

    /// How far behind what was said you hear it, in ms, through `preset`.
    fn added_delay_ms(preset: NoiseSuppression, block: usize) -> f64 {
        let (_monitor, mut feed, mut playback) = steady(preset);
        let (noisy, clean) = (fixture("keyboard-noisy.wav"), fixture("keyboard-clean.wav"));
        let heard = listen(&mut feed, &mut playback, &noisy, block, |_| {});
        lag_of(&heard, &clean) as f64 / 48.0
    }

    #[test]
    fn the_added_delay_stays_low() {
        // 512 frames is a common callback size (macOS); 480 is 10 ms (Windows).
        for block in [480, 512] {
            let off = added_delay_ms(Off, block);
            let standard = added_delay_ms(Standard, block);
            let strong = added_delay_ms(Strong, block);
            eprintln!(
                "added delay with {block}-frame callbacks: Off {off:.1} ms, Standard \
                 {standard:.1} ms, Strong {strong:.1} ms"
            );
            assert!(off <= 25.0 && standard <= 25.0, "{off} / {standard} ms");
            // Strong's own 30 ms (DFN3's) is the call's too.
            assert!(strong <= 45.0, "{strong} ms");
        }
    }

    #[test]
    fn the_microphones_side_never_allocates() {
        let (monitor, mut feed, _playback) = steady(Strong);
        let noisy: Vec<f32> = fixture("keyboard-noisy.wav")
            .iter()
            .map(|s| s / SCALE)
            .collect();
        let blocks: Vec<&[f32]> = noisy.chunks(512).collect();
        // Warm up: libwebrtc's processing sets itself up on its first frames.
        for block in &blocks[..30] {
            feed.hear(block, 1);
        }
        for (k, preset) in [Strong, Standard, Off, Strong].into_iter().enumerate() {
            monitor.set_preset(preset);
            let part = &blocks[30 + k * 20..50 + k * 20];
            let (allocations, first) = counting::during(|| {
                for block in part {
                    feed.hear(block, 1);
                }
            });
            assert_eq!(
                allocations,
                0,
                "{preset:?}; the first:\n{}",
                first.unwrap_or_default()
            );
        }
    }

    #[test]
    fn it_starts_from_how_loud_you_are_here_and_says_what_it_learned() {
        let (mut monitor, mut feed, _) = steady(Off);
        let quiet: Vec<f32> = sentence(QUIET).iter().map(|s| s / SCALE).collect();
        let loudest = |feed: &mut MonitorFeed| feed.hear(&quiet, 1);
        let first = loudest(&mut feed);
        monitor.tick();
        assert_eq!(monitor.learned(), None, "one sentence says little");
        let settled = (0..20).map(|_| loudest(&mut feed)).last().unwrap();
        monitor.tick();
        let level = monitor.learned().expect("learned");
        assert_eq!(monitor.learned(), None, "said once");
        assert!(settled > first * 3.0, "{first}, then {settled}");

        let setup = VoiceSetup {
            level: Some(level),
            ..Off.into()
        };
        let (_next, mut feed) = meter(setup, 48_000).unwrap();
        let first = loudest(&mut feed);
        assert!((first / settled).log10().abs() < 0.1, "{first}, {settled}");
    }

    /// Or there'd be nothing to see under the line, and no way to tell where it goes.
    #[test]
    fn under_the_line_you_set_the_meter_goes_on_and_nothing_plays() {
        let (monitor, mut feed, mut playback) = steady(Off);
        monitor.silent_below(Some(-10));
        let quiet: Vec<f32> = sentence(QUIET).iter().map(|s| s / SCALE).collect();
        let (mut out, mut shown) = ([1.0; 480], 0.0_f32);
        for _ in 0..2 {
            shown = 0.0;
            for frame in quiet.chunks(480) {
                shown = shown.max(feed.hear(frame, 1));
                playback.play(&mut out, 1);
            }
        }
        assert!(shown > 0.01, "{shown}");
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn playback_stays_close_behind_and_plays_silence_when_nothing_came() {
        let (_monitor, mut feed, mut playback) = steady(Off);
        let mut out = [1.0; 480];
        playback.play(&mut out, 1);
        assert!(out.iter().all(|s| *s == 0.0), "nothing heard yet: silence");
        // Half a second heard while the speakers were held up: what's old is skipped.
        for _ in 0..50 {
            feed.hear(&[0.1; 480], 1);
        }
        playback.play(&mut out, 1);
        assert!(
            playback.queue.slots() <= MAX_BEHIND_MS as usize * 48,
            "{} samples still queued",
            playback.queue.slots()
        );
    }

    #[test]
    fn what_you_hear_is_turned_to_the_volume_on_every_channel() {
        let (monitor, mut feed, mut playback) = steady(Off);
        monitor.set_volume(0.5);
        for _ in 0..3 {
            feed.hear(&[0.2; 480], 1);
        }
        let (mut at_half, mut at_full) = ([0.0; 960], [0.0; 960]);
        playback.play(&mut at_half, 2);
        monitor.set_volume(1.0);
        playback.play(&mut at_full, 2);
        for frame in at_half.chunks(2).chain(at_full.chunks(2)) {
            assert_eq!(frame[0], frame[1], "both ears");
        }
        let peak = |x: &[f32]| x.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!(peak(&at_half) > 0.0);
        monitor.set_volume(0.0);
        let mut muted = [1.0; 960];
        feed.hear(&[0.2; 480], 1);
        playback.play(&mut muted, 2);
        assert!(muted.iter().all(|s| *s == 0.0), "volume 0 plays nothing");
    }

    #[test]
    fn the_level_is_of_what_you_hear() {
        let (_monitor, mut feed, _) = steady(Strong);
        let noisy = fixture("keyboard-noisy.wav");
        // Keyboard alone, after the model settled: Strong takes most of it out.
        let mut loudest_heard: f32 = 0.0;
        for (k, chunk) in noisy[..48_000].chunks(480).enumerate() {
            let mic: Vec<f32> = chunk.iter().map(|s| s / SCALE).collect();
            let level = feed.hear(&mic, 1);
            if k >= 40 {
                loudest_heard = loudest_heard.max(level);
            }
        }
        let loudest_said = noisy[19_200..48_000]
            .iter()
            .fold(0.0_f32, |m, s| m.max(s.abs() / SCALE));
        assert!(
            loudest_heard < loudest_said / 4.0,
            "{loudest_heard} vs {loudest_said}"
        );
    }

    /// Stationary noise, the same every run: `seconds` at `rate`, peaking at `peak`
    /// (0 to 1), as a microphone gives it.
    fn hiss(seconds: f32, rate: u32, peak: f32) -> Vec<f32> {
        let mut state: u32 = 0x2545_f491;
        (0..(seconds * rate as f32) as usize)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 8) as f32 / (1u32 << 24) as f32 * 2.0 * peak - peak
            })
            .collect()
    }

    /// The loudest level `feed` shows for `audio` after its first `settle` seconds, fed
    /// in 10 ms blocks at `rate`.
    fn shown_after(feed: &mut MonitorFeed, audio: &[f32], rate: u32, settle: f32) -> f32 {
        let block = (rate / 100) as usize;
        let skip = (settle * 100.0) as usize;
        audio
            .chunks(block)
            .enumerate()
            .map(|(k, chunk)| (k, feed.hear(chunk, 1)))
            .filter(|(k, _)| *k >= skip)
            .fold(0.0, |m, (_, level)| m.max(level))
    }

    #[test]
    fn a_meter_shows_what_the_chain_leaves_of_steady_noise() {
        // A microphone at the rate the test prefers, and a headset's.
        for rate in [48_000, 16_000] {
            let noise = hiss(3.0, rate, 0.03);
            let shown_db = |preset: NoiseSuppression| {
                let clock = TestClock::still();
                let (processor, control) = CaptureNoise::with_clock(Some(IN_A_CALL), clock.clone());
                control.offer_dfn3(Ok(offloaded_dfn3(clock)));
                let (_monitor, mut feed) =
                    meter_from(preset.into(), rate, (processor, control)).unwrap();
                // After the suppressors have learnt the noise, as in a quiet room.
                let shown = shown_after(&mut feed, &noise, rate, 2.0);
                20.0 * (shown / 0.03).log10()
            };
            let (off, standard, strong) = (shown_db(Off), shown_db(Standard), shown_db(Strong));
            eprintln!(
                "{rate} Hz, steady noise: Off {off:.1} dB, Standard {standard:.1} dB, Strong {strong:.1} dB"
            );
            assert!(
                standard <= -3.0,
                "Standard takes some out: {standard:.1} dB"
            );
            assert!(strong <= -15.0, "Strong takes most out: {strong:.1} dB");
            assert!(strong < standard && standard < off);
        }
    }

    #[test]
    fn a_meter_needs_no_speakers_at_any_rate_a_microphone_runs_at() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let pair = CaptureNoise::with_clock(Some(IN_A_CALL), TestClock::still());
            assert!(meter_from(Off.into(), rate, pair).is_ok(), "{rate} Hz");
        }
        let pair = CaptureNoise::with_clock(Some(IN_A_CALL), TestClock::still());
        assert!(
            meter_from(Off.into(), 22_050, pair).is_err(),
            "not whole 10 ms frames"
        );
    }

    #[test]
    fn a_microphone_and_speakers_at_rates_it_cant_join_are_refused() {
        let pair = CaptureNoise::with_clock(Some(IN_A_CALL), TestClock::still());
        assert!(build(Off.into(), 47_900, 48_000, pair).is_err());
        let pair = CaptureNoise::with_clock(Some(IN_A_CALL), TestClock::still());
        assert!(build(Off.into(), 16_000, 48_000, pair).is_ok(), "a headset");
    }

    #[test]
    fn a_48_khz_microphone_plays_back_on_44_1_khz_headphones() {
        // A Bluetooth headset listening (not in call mode) often runs at 44.1 kHz only.
        let pair = CaptureNoise::with_clock(Some(IN_A_CALL), TestClock::still());
        let (_monitor, mut feed, mut playback) = build(Off.into(), 48_000, 44_100, pair).unwrap();
        let tone: Vec<f32> = (0..4_800)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin() * 0.3)
            .collect();
        let mut played = vec![0.0; 441];
        let mut heard = 0.0_f32;
        for chunk in tone.chunks(480) {
            feed.hear(chunk, 1);
            playback.play(&mut played, 1);
            heard = heard.max(played.iter().fold(0.0, |m, s| m.max(s.abs())));
        }
        assert!(heard > 0.1, "you're heard on the headphones: peak {heard}");
    }
}
