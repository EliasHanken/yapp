//! The suppressors and the processor on real audio (tests/fixtures/: speech with a
//! keyboard under it at 5 dB SNR, with a second of keyboard alone before it), their
//! fallbacks, and that the audio thread's side never allocates.
//!
//! The processor goes by a [`TestClock`] here, never the system's: one that stands still
//! for what comes out (no frame is ever over budget, and DFN3's results are always
//! waited for), and one the test moves for the fallbacks and gaps. So nothing here
//! depends on how fast or how loaded the machine is. Whether a real machine keeps up at
//! real time is a hardware check ([`hardware`], ignored: run by hand).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use livekit::webrtc::native::apm::AudioProcessingModule;
use livekit::webrtc::native::capture_processing::CaptureProcessor;

use super::clock::{self, Clock, SharedClock, TestClock};
use super::dfn3::Dfn3;
use super::frames::FrameCounts;
use super::offload::Offloaded;
use super::processor::{CLEAN_RUN, COOL_DOWN, COOL_DOWN_MAX};
use super::rnnoise::Rnnoise;
use super::{CaptureNoise, FRAME, NoiseControl, Running, Suppressor};
use yapp_client_core::call::NoiseFallback;

/// An M6 has no AMX unit, and the first instruction for it ends YAPP as you join a call. So only
/// chips known to have one use it, and not whatever comes next (third_party/README.md).
#[cfg(target_arch = "aarch64")]
#[test]
fn only_macs_known_to_have_the_amx_unit_use_it() {
    use tract_onnx::tract_core::tract_linalg::arm64::chip_has_amx;

    for chip in ["M1", "M2", "M3", "M4", "M5"] {
        for kind in ["", " Pro", " Max", " Ultra"] {
            let name = format!("Apple {chip}{kind}");
            assert!(chip_has_amx(&name), "{name}");
            // As the system hands it over.
            assert!(chip_has_amx(&format!("{name}\0")), "{name}");
            assert!(!chip_has_amx(&format!("{name} (Virtual)")), "{name}");
        }
    }
    // The empty one is a name that couldn't be read.
    for name in [
        "Apple M6",
        "Apple M6 Pro",
        "Apple M10",
        "Apple",
        "M1",
        "\0",
        "",
    ] {
        assert!(!chip_has_amx(name), "{name}");
    }
}

/// Such a Mac takes the routines every chip has, and YAPP goes on.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn a_mac_that_doesnt_say_its_name_ends_nothing() {
    use tract_onnx::tract_core::tract_linalg::arm64::{apple_get_syscall, chip_has_amx};

    assert!(apple_get_syscall("machdep.cpu.brand_string").starts_with("Apple"));
    let nothing = apple_get_syscall("yapp.no.such.key");
    assert_eq!(nothing, "");
    assert!(!chip_has_amx(&nothing));
}

pub(crate) fn fixture(name: &str) -> Vec<f32> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let mut reader = hound::WavReader::open(&path).unwrap();
    assert_eq!(reader.spec().sample_rate, 48_000);
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| f32::from(s.unwrap()))
        .collect();
    // Whole frames.
    samples[..samples.len() / FRAME * FRAME].to_vec()
}

/// Where the fixture has noise alone: its first second (after the suppressors' first
/// 300 ms, while they settle) and its last 0.4 s.
pub(super) fn noise_only(len: usize) -> Vec<std::ops::Range<usize>> {
    vec![14_400..48_000, len - 19_200..len]
}

pub(super) fn power(x: &[f32], ranges: &[std::ops::Range<usize>]) -> f64 {
    let (mut sum, mut n) = (0.0, 0);
    for r in ranges {
        for s in &x[r.clone()] {
            sum += f64::from(*s).powi(2);
            n += 1;
        }
    }
    sum / n as f64
}

pub(super) fn db(ratio: f64) -> f64 {
    10.0 * ratio.log10()
}

/// `output` moved earlier by `lag`, padded with silence to `len`.
fn shifted(output: &[f32], lag: usize, len: usize) -> Vec<f32> {
    let mut x: Vec<f32> = output[lag.min(output.len())..].to_vec();
    x.resize(len, 0.0);
    x
}

/// The lag (in samples) at which `output` best matches `reference`.
pub(super) fn lag_of(output: &[f32], reference: &[f32]) -> usize {
    let score = |lag: usize| -> f64 {
        reference
            .iter()
            .zip(&output[lag..])
            .map(|(r, o)| f64::from(*r) * f64::from(*o))
            .sum()
    };
    (0..3_000)
        .step_by(4)
        .max_by(|a, b| score(*a).total_cmp(&score(*b)))
        .unwrap()
}

/// Scale-invariant signal-to-distortion ratio of `estimate` against `reference`, in dB.
pub(super) fn si_sdr(estimate: &[f32], reference: &[f32]) -> f64 {
    let dot: f64 = estimate
        .iter()
        .zip(reference)
        .map(|(e, r)| f64::from(*e) * f64::from(*r))
        .sum();
    let energy: f64 = reference.iter().map(|r| f64::from(*r).powi(2)).sum();
    let alpha = dot / energy;
    let (mut target, mut noise) = (0.0, 0.0);
    for (e, r) in estimate.iter().zip(reference) {
        let t = alpha * f64::from(*r);
        target += t * t;
        noise += (f64::from(*e) - t).powi(2);
    }
    db(target / noise)
}

pub(super) struct Scores {
    /// Noise taken out where there's no speech, in dB.
    pub noise_removed: f64,
    /// SI-SDR of the output, and of the input, against the clean speech.
    pub si_sdr: f64,
    pub si_sdr_before: f64,
}

pub(super) fn score(output: &[f32]) -> Scores {
    let (noisy, clean) = (fixture("keyboard-noisy.wav"), fixture("keyboard-clean.wav"));
    let aligned = shifted(output, lag_of(output, &clean), clean.len());
    let quiet = noise_only(clean.len());
    Scores {
        noise_removed: db(power(&noisy, &quiet) / power(&aligned, &quiet)),
        si_sdr: si_sdr(&aligned, &clean),
        si_sdr_before: si_sdr(&noisy, &clean),
    }
}

pub(super) fn run(suppressor: &mut dyn Suppressor, input: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0; input.len()];
    for (i, o) in input.chunks(FRAME).zip(out.chunks_mut(FRAME)) {
        suppressor.process(i, o);
    }
    out
}

fn assert_dfn3_cleans_the_fixture(what: &str, output: &[f32]) {
    let s = score(output);
    eprintln!(
        "{what}: {:.1} dB of noise removed, SI-SDR {:.1} dB (input {:.1} dB)",
        s.noise_removed, s.si_sdr, s.si_sdr_before
    );
    assert!(s.noise_removed >= 30.0, "{what}: {:.1} dB", s.noise_removed);
    assert!(
        s.si_sdr >= s.si_sdr_before + 12.0,
        "{what}: {:.1} dB",
        s.si_sdr
    );
}

#[test]
fn dfn3_takes_the_keyboard_out_of_the_pauses_and_keeps_the_speech() {
    let mut dfn3 = Dfn3::load().unwrap();
    assert_dfn3_cleans_the_fixture("DFN3", &run(&mut dfn3, &fixture("keyboard-noisy.wav")));
}

#[test]
fn rnnoise_takes_some_of_it_out_and_keeps_the_speech() {
    let s = score(&run(&mut Rnnoise::new(), &fixture("keyboard-noisy.wav")));
    eprintln!(
        "RNNoise: {:.1} dB of noise removed, SI-SDR {:.1} dB (input {:.1} dB)",
        s.noise_removed, s.si_sdr, s.si_sdr_before
    );
    assert!(s.noise_removed >= 20.0, "{:.1} dB", s.noise_removed);
    assert!(s.si_sdr >= s.si_sdr_before + 6.0, "{:.1} dB", s.si_sdr);
}

/// A processor and its control, on a clock that stands still ([`TestClock::still`]):
/// it never falls back for being slow, and what comes out is the same on any machine.
fn processor(gain: bool) -> (CaptureNoise, NoiseControl, Arc<TestClock>) {
    let clock = TestClock::still();
    let (processor, control) = CaptureNoise::with_clock(gain, clock.clone());
    (processor, control, clock)
}

/// DFN3 on its thread, its hand-over going by `clock`.
pub(crate) fn offloaded_dfn3(clock: SharedClock) -> Offloaded {
    Offloaded::start(clock, || Ok(Box::new(Dfn3::load()?))).unwrap()
}

/// Sleeps until frame `k` of a call that started at `start` is due: a frame each 10 ms.
fn wait_for_frame(start: Instant, k: usize) {
    let due = start + Duration::from_millis(10 * k as u64);
    thread::sleep(due.saturating_duration_since(Instant::now()));
}

/// Feeds `audio` to `processor` in 10 ms frames at `rate`, in place, at real time if
/// `paced`. Allocates nothing itself.
fn frames(processor: &mut CaptureNoise, audio: &mut [f32], rate: usize, paced: bool) {
    let start = Instant::now();
    for (k, chunk) in audio.chunks_mut(rate / 100).enumerate() {
        if paced {
            wait_for_frame(start, k);
        }
        processor.process_frame(chunk);
    }
}

/// The fixture through libwebrtc's capture hook, with `processor` in it; at real time if
/// `paced`.
fn through_the_hook(processor: CaptureNoise, paced: bool) -> Vec<f32> {
    let mut apm = AudioProcessingModule::new(false, false, false, false);
    apm.capture_post_processor().set(Box::new(processor));
    let noisy = fixture("keyboard-noisy.wav");
    let mut out: Vec<f32> = Vec::with_capacity(noisy.len());
    let start = Instant::now();
    for (k, chunk) in noisy.chunks(FRAME).enumerate() {
        if paced {
            wait_for_frame(start, k);
        }
        let mut pcm: Vec<i16> = chunk.iter().map(|s| *s as i16).collect();
        apm.process_stream(&mut pcm, 48_000, 1).unwrap();
        out.extend(pcm.iter().map(|s| f32::from(*s)));
    }
    out
}

#[test]
fn strong_runs_dfn3_in_libwebrtcs_capture_hook() {
    let (processor, control, clock) = processor(false);
    control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    control.want(true);
    let out = through_the_hook(processor, false);
    assert_eq!(control.running(), Running::Dfn3);
    assert_dfn3_cleans_the_fixture("DFN3 in the hook", &out);
}

#[test]
fn off_and_standard_leave_the_audio_as_it_is() {
    let (mut processor, control, clock) = processor(false);
    control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    let noisy = fixture("keyboard-noisy.wav");
    let mut out = noisy[..FRAME * 20].to_vec();
    frames(&mut processor, &mut out, 48_000, false);
    assert_eq!(out, &noisy[..FRAME * 20]);
    assert_eq!(control.running(), Running::Bypass);
}

/// Never gives a result back until its [`Release`] is dropped (or opens it): a model far
/// too slow for the machine. It waits by sleeping, not on a channel: that would park its
/// thread, and could take the wake-up meant to stop it.
pub(super) struct Stuck(Arc<AtomicBool>);

/// Lets its [`Stuck`] go, when dropped; or for a while, as the test says.
pub(super) struct Release(Arc<AtomicBool>);

impl Release {
    /// The model keeps up from now on (`true`), or is stuck again.
    pub(super) fn open(&self, open: bool) {
        self.0.store(open, Ordering::SeqCst);
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

pub(super) fn stuck() -> (Stuck, Release) {
    let released = Arc::new(AtomicBool::new(false));
    (Stuck(released.clone()), Release(released))
}

impl Suppressor for Stuck {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        while !self.0.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        output.copy_from_slice(input);
    }

    fn delay(&self) -> usize {
        0
    }
}

/// Takes `took` of `clock`'s time a frame: a light suppressor too slow for the machine.
struct Slow {
    clock: Arc<TestClock>,
    took: Duration,
}

impl Suppressor for Slow {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        self.clock.advance(self.took);
        output.copy_from_slice(input);
    }

    fn delay(&self) -> usize {
        0
    }
}

#[test]
fn dfn3_too_slow_for_the_machine_falls_back_to_rnnoise_then_to_standard() {
    // A frame each 10 ms of the test's time; each look at it moves it on a little, so
    // waiting for a result in a burst ends.
    let clock = TestClock::stepping(Duration::from_micros(50));
    let (processor, control) = CaptureNoise::with_clock(false, clock.clone());
    let mut processor = processor.with_light(Box::new(Slow {
        clock: clock.clone(),
        took: Duration::from_millis(5),
    }));
    // Dropped before the processor, also if an assertion fails: DFN3's thread stops.
    let (stuck, release) = stuck();
    control.offer_dfn3(Offloaded::start(clock.clone(), move || Ok(Box::new(stuck))));
    control.want(true);
    let noisy = fixture("keyboard-noisy.wav");

    // What runs from which frame on.
    let mut seen = vec![];
    for (n, chunk) in noisy[..FRAME * 40].to_vec().chunks_mut(FRAME).enumerate() {
        clock.advance(Duration::from_millis(10));
        processor.process_frame(chunk);
        if seen.last().map(|(_, running)| running) != Some(&control.running()) {
            seen.push((n, control.running()));
        }
    }
    // DFN3: frames 0 to 2 are its start, whose results may come late; 3 to 6 are late,
    // and the fourth in a second is one too many. Then RNNoise is over its 3 ms each
    // frame: four times, and it gives up.
    assert_eq!(
        seen,
        [
            (0, Running::Dfn3),
            (7, Running::Rnnoise),
            (11, Running::GaveUp)
        ],
        "DFN3 came back late too often; then the light one ran over its budget too"
    );
    let mut out = noisy[..FRAME].to_vec();
    processor.process_frame(&mut out);
    assert_eq!(out, &noisy[..FRAME], "given up, the audio passes");

    // Asked for again (Strong chosen anew): another chance, DFN3 first.
    control.want(false);
    control.want(true);
    assert_eq!(control.running(), Running::Starting);
    clock.advance(Duration::from_millis(10));
    processor.process_frame(&mut out);
    assert_eq!(control.running(), Running::Dfn3);
    drop(release);
}

#[test]
fn late_and_burst_frames_are_counted_for_the_call() {
    // As above: DFN3 never answers. Frames 0 to 2 are its start (excused, each wait
    // running out); 3 to 6 are late; then RNNoise runs.
    let clock = TestClock::stepping(Duration::from_micros(50));
    let (mut processor, control) = CaptureNoise::with_clock(false, clock.clone());
    let (stuck, release) = stuck();
    control.offer_dfn3(Offloaded::start(clock.clone(), move || Ok(Box::new(stuck))));
    control.want(true);
    for chunk in fixture("keyboard-noisy.wav")[..FRAME * 12]
        .to_vec()
        .chunks_mut(FRAME)
    {
        clock.advance(Duration::from_millis(10));
        processor.process_frame(chunk);
    }
    assert_eq!(control.running(), Running::Rnnoise);
    assert_eq!(
        control.frames(),
        FrameCounts {
            frames: 7,
            late: 4,
            bursts: 3,
            stood_in: 7,
        }
    );
    drop(release);
}

/// Feeds `frames` frames of silence a frame each 10 ms of `clock`'s time; what runs
/// after, and why if it's a fallback.
fn frames_of_silence(
    processor: &mut CaptureNoise,
    control: &NoiseControl,
    clock: &TestClock,
    frames: usize,
) -> (Running, Option<NoiseFallback>) {
    for _ in 0..frames {
        clock.advance(Duration::from_millis(10));
        processor.process_frame(&mut [0.0; FRAME]);
    }
    control.running_and_why()
}

/// Waits until DFN3's thread worked through what queued up while its model was stuck,
/// so the next frames find room: well under a millisecond as a rule, but a loaded
/// machine may not run the thread at once.
pub(super) fn until_dfn3_has_room(processor: &CaptureNoise) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !processor.dfn3_has_room() {
        assert!(Instant::now() < deadline, "DFN3's thread never caught up");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn dfn3_too_slow_says_why_and_is_tried_again_after_a_cool_down_that_grows() {
    // DFN3 stuck, on a clock whose every look moves it on: each wait for a result ends.
    let clock = TestClock::stepping(Duration::from_micros(50));
    let (mut processor, control) = CaptureNoise::with_clock(false, clock.clone());
    let (stuck, model) = stuck();
    control.offer_dfn3(Offloaded::start(clock.clone(), move || Ok(Box::new(stuck))));
    control.want(true);
    let slow = (Running::Rnnoise, Some(NoiseFallback::TooSlow));
    macro_rules! run {
        ($frames:expr) => {
            frames_of_silence(&mut processor, &control, &clock, $frames)
        };
    }
    assert_eq!(run!(12), slow, "late too often: RNNoise, and why");

    // Not before the cool-down; then DFN3 again, still too slow: back to RNNoise.
    clock.advance(COOL_DOWN - Duration::from_millis(500));
    assert_eq!(run!(1), slow);
    assert_eq!(control.retries(), 0);
    clock.advance(Duration::from_millis(500));
    assert_eq!(run!(1), (Running::Dfn3, None), "tried again");
    assert_eq!(control.retries(), 1);
    assert_eq!(run!(12), slow);

    // The next try waits twice as long. Meanwhile the machine has time again: the
    // model answers at once, and every result is waited for.
    model.open(true);
    clock.set_step(Duration::ZERO);
    until_dfn3_has_room(&processor);
    clock.advance(2 * COOL_DOWN - Duration::from_millis(500));
    assert_eq!(run!(1), slow, "not yet: the cool-down doubled");
    clock.advance(Duration::from_millis(500));
    assert_eq!(
        run!(30),
        (Running::Dfn3, None),
        "it keeps up now: Strong stays"
    );
    assert_eq!(control.retries(), 2);
    assert!(2 * COOL_DOWN <= COOL_DOWN_MAX);
    drop(model);
}

#[test]
fn ten_minutes_of_strong_without_trouble_earns_the_first_cool_down_again() {
    let clock = TestClock::stepping(Duration::from_micros(50));
    let (mut processor, control) = CaptureNoise::with_clock(false, clock.clone());
    let (stuck, model) = stuck();
    control.offer_dfn3(Offloaded::start(clock.clone(), move || Ok(Box::new(stuck))));
    control.want(true);
    macro_rules! run {
        ($frames:expr) => {
            frames_of_silence(&mut processor, &control, &clock, $frames)
        };
    }
    // Too slow; tried again after the first cool-down, and it keeps up: the next
    // cool-down would be twice as long.
    assert_eq!(run!(12).0, Running::Rnnoise);
    model.open(true);
    clock.set_step(Duration::ZERO);
    until_dfn3_has_room(&processor);
    clock.advance(COOL_DOWN);
    assert_eq!(run!(30).0, Running::Dfn3);
    assert_eq!(control.retries(), 1);

    // Ten minutes of it, a frame each 10 ms but for the clock's jumps (90 ms each, under
    // a gap in capture).
    let start = clock.now();
    while clock.now().duration_since(start) < CLEAN_RUN {
        clock.advance(Duration::from_millis(80));
        assert_eq!(run!(1).0, Running::Dfn3);
    }

    // Too slow again: back after the first cool-down, not the doubled one.
    model.open(false);
    clock.set_step(Duration::from_micros(50));
    assert_eq!(run!(12).0, Running::Rnnoise);
    model.open(true);
    clock.set_step(Duration::ZERO);
    until_dfn3_has_room(&processor);
    clock.advance(COOL_DOWN);
    assert_eq!(run!(1).0, Running::Dfn3, "after the first cool-down");
    assert_eq!(control.retries(), 2);
    drop(model);
}

#[test]
fn choosing_strong_again_resets_the_cool_down() {
    let clock = TestClock::stepping(Duration::from_micros(50));
    let (mut processor, control) = CaptureNoise::with_clock(false, clock.clone());
    let (stuck, model) = stuck();
    control.offer_dfn3(Offloaded::start(clock.clone(), move || Ok(Box::new(stuck))));
    control.want(true);
    let mut run = |frames| frames_of_silence(&mut processor, &control, &clock, frames);
    assert_eq!(run(12).0, Running::Rnnoise);
    clock.advance(COOL_DOWN);
    assert_eq!(run(12).0, Running::Rnnoise, "tried again, too slow again");
    // Chosen anew: a try at once, and the first cool-down after it.
    control.want(false);
    control.want(true);
    assert_eq!(run(1).0, Running::Dfn3);
    assert_eq!(run(12).0, Running::Rnnoise);
    clock.advance(COOL_DOWN);
    assert_eq!(
        run(1).0,
        Running::Dfn3,
        "after the first cool-down, not the doubled one"
    );
    assert_eq!(control.retries(), 2);
    drop(model);
}

#[test]
fn each_fallback_says_why() {
    // A 16 kHz headset: RNNoise through resampling.
    let (mut processor, control, clock) = processor(false);
    control.offer_dfn3(Ok(offloaded_dfn3(clock.clone())));
    control.want(true);
    processor.initialize(16_000, 1);
    processor.process_frame(&mut [0.0; 160]);
    assert_eq!(
        control.running_and_why(),
        (Running::Rnnoise, Some(NoiseFallback::LowRateMicrophone))
    );
    // A rate it can't resample: given up.
    processor.initialize(11_025, 1);
    processor.process_frame(&mut [0.0; 110]);
    assert_eq!(
        control.running_and_why(),
        (Running::GaveUp, Some(NoiseFallback::Unavailable))
    );
    // A model that didn't load: RNNoise in its place.
    let (mut processor, control, _clock) = super::tests::processor(false);
    control.offer_dfn3(Err("no model".into()));
    control.want(true);
    processor.process_frame(&mut [0.0; FRAME]);
    assert_eq!(
        control.running_and_why(),
        (Running::Rnnoise, Some(NoiseFallback::Unavailable))
    );
    // DFN3 running: no fallback, nothing to say.
    let (mut processor, control, clock) = super::tests::processor(false);
    control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    control.want(true);
    processor.process_frame(&mut [0.0; FRAME]);
    assert_eq!(control.running_and_why(), (Running::Dfn3, None));
}

#[test]
fn alone_the_light_one_stands_in_and_dfn3_is_back_with_the_first_to_come() {
    let noisy = fixture("keyboard-noisy.wav")[60_000..].to_vec();
    let (mut processor, control, clock) = processor(false);
    control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    control.want(true);
    let _ = loudest_out(&mut processor, Some(&noisy), 20);
    assert_eq!(control.running_and_why(), (Running::Dfn3, None));
    let with_others = control.frames().frames;

    control.alone(true);
    let talking = loudest_out(&mut processor, Some(&noisy), 80);
    assert_eq!(control.running_and_why(), (Running::Resting, None));
    assert_eq!(control.frames().frames, with_others, "DFN3 got nothing");
    assert!(talking > 1_000.0, "your own ring still lights: {talking}");

    control.alone(false);
    let mut frame = [0.0; FRAME];
    processor.process_frame(&mut frame);
    assert_eq!(control.running_and_why(), (Running::Dfn3, None));
    assert_eq!(control.frames().frames, with_others + 1);
    let left = frame.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(left < NOTHING, "nothing from while you were alone: {left}");
}

#[test]
fn alone_dfn3_still_runs_for_what_listens_on_this_computer() {
    let (mut processor, control, clock) = processor(false);
    control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    control.want(true);
    control.alone(true);
    processor.heard_here(true);
    processor.process_frame(&mut [0.0; FRAME]);
    assert_eq!(control.running(), Running::Dfn3);
    processor.heard_here(false);
    processor.process_frame(&mut [0.0; FRAME]);
    assert_eq!(control.running(), Running::Resting);
}

#[test]
fn alone_a_dfn3_that_was_too_slow_isnt_said_to_run_again_untried() {
    let clock = TestClock::stepping(Duration::from_micros(50));
    let (mut processor, control) = CaptureNoise::with_clock(false, clock.clone());
    let (stuck, model) = stuck();
    control.offer_dfn3(Offloaded::start(clock.clone(), move || Ok(Box::new(stuck))));
    control.want(true);
    let mut run = |frames| frames_of_silence(&mut processor, &control, &clock, frames);
    let slow = (Running::Rnnoise, Some(NoiseFallback::TooSlow));
    assert_eq!(run(12), slow);
    control.alone(true);
    clock.advance(COOL_DOWN);
    assert_eq!(run(1), slow);
    assert_eq!(control.retries(), 0, "nobody is there to try it for");
    // Somebody comes: the try that was due.
    control.alone(false);
    assert_eq!(run(1).0, Running::Dfn3);
    assert_eq!(control.retries(), 1);
    drop(model);
}

/// The fixture at 16 kHz (every third sample: it has little above 8 kHz), through
/// `processor` set for Strong with DFN3 offered; at real time if `paced`. Returns the
/// noise taken out of its first second, after 300 ms: the keyboard alone.
fn through_a_16_khz_headset(
    processor: &mut CaptureNoise,
    control: &NoiseControl,
    dfn3: Offloaded,
    paced: bool,
) -> f64 {
    control.offer_dfn3(Ok(dfn3));
    control.want(true);
    processor.initialize(16_000, 1);
    let noisy: Vec<f32> = fixture("keyboard-noisy.wav")
        .into_iter()
        .step_by(3)
        .collect();
    let mut out = noisy.clone();
    frames(processor, &mut out, 16_000, paced);
    let quiet = 4_800..16_000;
    db(power(&noisy, std::slice::from_ref(&quiet)) / power(&out, std::slice::from_ref(&quiet)))
}

#[test]
fn a_16_khz_headset_gets_rnnoise_through_resampling() {
    let (mut processor, control, clock) = processor(false);
    let removed = through_a_16_khz_headset(&mut processor, &control, offloaded_dfn3(clock), false);
    assert_eq!(control.running(), Running::Rnnoise, "DFN3 is 48 kHz only");
    eprintln!("RNNoise at 16 kHz: {removed:.1} dB of noise removed");
    assert!(removed >= 15.0, "{removed:.1} dB");
}

#[test]
fn a_capture_rate_it_cant_resample_gives_up_and_passes_the_audio() {
    let (mut processor, control, _clock) = processor(false);
    control.want(true);
    processor.initialize(47_900, 1);
    let mut frame = vec![100.0; 479];
    processor.process_frame(&mut frame);
    assert_eq!(control.running(), Running::GaveUp);
    assert!(frame.iter().all(|s| *s == 100.0));
}

#[test]
fn other_channels_get_the_first_ones_result() {
    let (mut processor, control, _clock) = processor(false);
    control.want(true);
    let noisy = fixture("keyboard-noisy.wav");
    let (mut left, mut right) = (noisy[..FRAME].to_vec(), noisy[FRAME..2 * FRAME].to_vec());
    CaptureProcessor::process(&mut processor, 0, &mut left);
    CaptureProcessor::process(&mut processor, 1, &mut right);
    assert_eq!(left, right);
}

/// Panics on its `n`th frame.
struct PanicsAt(usize);

impl Suppressor for PanicsAt {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        assert!(self.0 > 0, "a bug in a suppressor");
        self.0 -= 1;
        output.copy_from_slice(input);
    }

    fn delay(&self) -> usize {
        0
    }
}

#[test]
fn a_panic_in_the_processor_gives_up_so_libwebrtcs_suppressor_takes_over() {
    let (processor, control, _clock) = processor(true);
    let mut processor = processor.with_light(Box::new(PanicsAt(3)));
    control.want(true);
    let noisy = fixture("keyboard-noisy.wav");
    for (n, chunk) in noisy.chunks(FRAME).take(10).enumerate() {
        let mut frame = chunk.to_vec();
        CaptureProcessor::process(&mut processor, 0, &mut frame);
        if n >= 3 {
            assert_eq!(control.running(), Running::GaveUp, "frame {n}");
            assert_eq!(frame, chunk, "frame {n}: the audio passes as captured");
        }
    }
    // Not even a fresh choice of Strong brings a broken processor back.
    control.want(false);
    control.want(true);
    let mut frame = noisy[..FRAME].to_vec();
    processor.process_frame(&mut frame);
    assert_eq!(control.running(), Running::GaveUp);
}

/// Feeds `frames` frames of `audio` (silence if `None`); returns the loudest sample that
/// came out.
fn loudest_out(processor: &mut CaptureNoise, audio: Option<&[f32]>, frames: usize) -> f32 {
    let mut loudest = 0.0f32;
    for k in 0..frames {
        let mut frame = match audio {
            Some(a) => a[(k * FRAME) % (a.len() - FRAME)..][..FRAME].to_vec(),
            None => vec![0.0; FRAME],
        };
        processor.process_frame(&mut frame);
        loudest = frame.iter().fold(loudest, |m, s| m.max(s.abs()));
    }
    loudest
}

/// Quieter than any microphone's own noise: -78 dBFS.
const NOTHING: f32 = 4.0;

#[test]
fn resuming_strong_sends_nothing_from_before_the_pause() {
    // Talking, which every suppressor lets through.
    let noisy = fixture("keyboard-noisy.wav")[60_000..].to_vec();
    for dfn3 in [true, false] {
        // The clock moves only for the gap below.
        let (mut processor, control, clock) = processor(false);
        if dfn3 {
            control.offer_dfn3(Ok(offloaded_dfn3(clock.clone())));
        }
        control.want(true);
        let ran = if dfn3 {
            Running::Dfn3
        } else {
            Running::Rnnoise
        };

        // Switched away and back: Off for a moment, then Strong on silence.
        let talking = loudest_out(&mut processor, Some(&noisy), 80);
        assert!(talking > 1_000.0, "{ran:?}: {talking}");
        control.want(false);
        let _ = loudest_out(&mut processor, None, 3);
        control.want(true);
        let after_switch = loudest_out(&mut processor, None, 10);
        assert_eq!(control.running(), ran);
        assert!(
            after_switch < NOTHING,
            "{ran:?} after a switch: {after_switch}"
        );

        // A gap in capture (muted: libwebrtc stops capturing), then silence.
        assert!(loudest_out(&mut processor, Some(&noisy), 80) > 1_000.0);
        clock.advance(Duration::from_millis(300));
        let after_gap = loudest_out(&mut processor, None, 10);
        assert_eq!(control.running(), ran);
        assert!(after_gap < NOTHING, "{ran:?} after a gap: {after_gap}");
    }
}

/// Counts allocations made on threads that ask it to, and says where the first was.
#[allow(unsafe_code)]
pub(crate) mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::backtrace::Backtrace;
    use std::cell::{Cell, RefCell};

    thread_local! {
        static COUNT: Cell<Option<usize>> = const { Cell::new(None) };
        static FIRST: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    fn note() {
        let _ = COUNT.try_with(|c| {
            if let Some(n) = c.get() {
                // Not counting while the backtrace allocates.
                c.set(None);
                if n == 0 {
                    let trace = Backtrace::force_capture().to_string();
                    let _ = FIRST.try_with(|f| *f.borrow_mut() = Some(trace));
                }
                c.set(Some(n + 1));
            }
        });
    }

    struct Counting;

    // SAFETY: forwards to the system allocator unchanged; only counts.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note();
            // SAFETY: the caller's contract, passed on.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            note();
            // SAFETY: the caller's contract, passed on.
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            note();
            // SAFETY: the caller's contract, passed on.
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    /// Allocations and frees on this thread while `f` runs, and where the first was.
    pub(crate) fn during(f: impl FnOnce()) -> (usize, Option<String>) {
        COUNT.with(|c| c.set(Some(0)));
        f();
        let count = COUNT.with(|c| c.replace(None)).unwrap_or(0);
        (count, FIRST.with(|f| f.borrow_mut().take()))
    }
}

#[test]
fn the_audio_threads_side_never_allocates() {
    for (rate, ran) in [(48_000usize, Running::Dfn3), (16_000, Running::Rnnoise)] {
        let (mut processor, control, clock) = processor(true);
        control.offer_dfn3(Ok(offloaded_dfn3(clock)));
        control.want(true);
        processor.initialize(rate as i32, 1);
        let noisy: Vec<f32> = fixture("keyboard-noisy.wav")
            .into_iter()
            .step_by(48_000 / rate)
            .collect();
        // Warm up: the gain's module sets itself up on its first frame.
        frames(
            &mut processor,
            &mut noisy[..rate / 100 * 30].to_vec(),
            rate,
            false,
        );
        let mut rest = noisy[rate / 100 * 30..rate / 100 * 130].to_vec();
        let (allocations, first) =
            counting::during(|| frames(&mut processor, &mut rest, rate, false));
        assert_eq!(control.running(), ran, "{rate} Hz");
        assert_eq!(
            allocations,
            0,
            "{rate} Hz ({ran:?}); the first:\n{}",
            first.unwrap_or_default()
        );
    }
}

#[test]
fn a_model_handed_over_mid_call_is_picked_up_at_the_next_frame() {
    let (mut processor, control, clock) = processor(false);
    control.want(true);
    let mut frame = vec![0.0; FRAME];
    processor.process_frame(&mut frame);
    assert_eq!(control.running(), Running::Rnnoise, "no model yet");
    control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    processor.process_frame(&mut frame);
    assert_eq!(control.running(), Running::Dfn3);
}

#[test]
fn while_dfn3_loads_rnnoise_stands_in_as_strong_and_then_dfn3_takes_over() {
    let (mut processor, control, _clock) = processor(false);
    control.want(true);
    // DFN3 loads once the test says so.
    let (go, wait) = mpsc::channel::<()>();
    control.load(move || {
        let _ = wait.recv();
        Ok(Box::new(Dfn3::load()?))
    });
    let mut frame = vec![0.0; FRAME];
    processor.process_frame(&mut frame);
    assert_eq!(
        control.running(),
        Running::Starting,
        "not a fallback: it's coming"
    );
    drop(go);
    // Only so a bug can't hang the test: loading takes well under a second.
    let start = Instant::now();
    while control.running() != Running::Dfn3 {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "{:?}",
            control.running()
        );
        thread::sleep(Duration::from_millis(10));
        processor.process_frame(&mut frame);
    }
}

/// What each suppressor costs a frame, and adds in delay, on this machine: for
/// docs/research/noise-suppression.md. Run in release:
/// `cargo test --release -p yapp-media-livekit --lib cost_per_frame -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement; run by hand in release"]
fn cost_per_frame() {
    let noisy = fixture("keyboard-noisy.wav");
    // `paced`: a frame every 10 ms, as in a call, rather than back to back.
    let report = |name: &str, delay: usize, paced: bool, f: &mut dyn FnMut(&[f32], &mut [f32])| {
        let mut out = vec![0.0; FRAME];
        let mut times = vec![];
        for _ in 0..3 {
            let start = Instant::now();
            for (k, chunk) in noisy.chunks(FRAME).enumerate() {
                if paced {
                    let due = start + Duration::from_millis(10 * k as u64);
                    thread::sleep(due.saturating_duration_since(Instant::now()));
                }
                let started = Instant::now();
                f(chunk, &mut out);
                times.push(started.elapsed().as_secs_f64() * 1e3);
            }
        }
        times.sort_by(f64::total_cmp);
        let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
        eprintln!(
            "{name}: median {:.3} ms, p99 {:.3} ms, max {:.3} ms a 10 ms frame; adds {:.1} ms",
            at(0.5),
            at(0.99),
            at(1.0),
            delay as f64 / 48.0
        );
    };
    let mut dfn3 = Dfn3::load().unwrap();
    let delay = dfn3.delay();
    report("DFN3 (on its thread)", delay + FRAME, false, &mut |i, o| {
        dfn3.process(i, o)
    });
    let mut rnnoise = Rnnoise::new();
    let delay = rnnoise.delay();
    report("RNNoise", delay, false, &mut |i, o| rnnoise.process(i, o));

    // The audio thread's side of Strong, as it runs in a call: DFN3 handed over, and
    // gain control.
    let (mut processor, control) = CaptureNoise::new(true);
    control.offer_dfn3(Ok(offloaded_dfn3(clock::system())));
    control.want(true);
    report("Strong, the audio thread's side", 0, true, &mut |i, o| {
        o.copy_from_slice(i);
        processor.process_frame(o);
    });
    assert_eq!(control.running(), Running::Dfn3);

    // DFN3's set-up, at the start of a call or on switching to Strong.
    let started = Instant::now();
    let _ = Dfn3::load().unwrap();
    eprintln!(
        "DFN3 set-up: {:.0} ms",
        started.elapsed().as_secs_f64() * 1e3
    );
}

/// Hardware checks: the processor at real time on the system's clock, which a shared CI
/// machine (two to four cores, other jobs) can't promise. Run by hand on real machines,
/// in release, with the hand-over's (`noise::offload::hardware`):
/// `cargo test --release -p yapp-media-livekit --lib hardware -- --ignored --test-threads=1`.
mod hardware {
    use super::*;

    #[test]
    #[ignore = "a hardware check; run by hand"]
    fn strong_keeps_dfn3_in_libwebrtcs_capture_hook_at_real_time() {
        let (processor, control) = CaptureNoise::new(false);
        control.offer_dfn3(Ok(offloaded_dfn3(clock::system())));
        control.want(true);
        let out = through_the_hook(processor, true);
        assert_eq!(
            control.running(),
            Running::Dfn3,
            "no fallback on this machine"
        );
        assert_dfn3_cleans_the_fixture("DFN3 in the hook, at real time", &out);
    }

    #[test]
    #[ignore = "a hardware check; run by hand"]
    fn a_16_khz_headset_keeps_rnnoise_at_real_time() {
        let (mut processor, control) = CaptureNoise::new(false);
        let dfn3 = offloaded_dfn3(clock::system());
        let removed = through_a_16_khz_headset(&mut processor, &control, dfn3, true);
        assert_eq!(
            control.running(),
            Running::Rnnoise,
            "RNNoise and its resampling within budget on this machine"
        );
        assert!(removed >= 15.0, "{removed:.1} dB");
    }
}
