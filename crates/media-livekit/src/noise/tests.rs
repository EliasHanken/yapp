//! The suppressors and the processor on real audio (tests/fixtures/: speech with a
//! keyboard under it at 5 dB SNR, with a second of keyboard alone before it), their
//! fallbacks, and that the audio thread's side never allocates.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use livekit::webrtc::native::apm::AudioProcessingModule;
use livekit::webrtc::native::capture_processing::CaptureProcessor;

use super::dfn3::Dfn3;
use super::offload::Offloaded;
use super::rnnoise::Rnnoise;
use super::{CaptureNoise, FRAME, Running, Suppressor};

/// Held by the tests that run models or keep time, so they don't slow each other down
/// into a fallback.
pub(super) fn heavy() -> std::sync::MutexGuard<'static, ()> {
    static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    HEAVY.lock().unwrap_or_else(|p| p.into_inner())
}

fn fixture(name: &str) -> Vec<f32> {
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
fn noise_only(len: usize) -> Vec<std::ops::Range<usize>> {
    vec![14_400..48_000, len - 19_200..len]
}

fn power(x: &[f32], ranges: &[std::ops::Range<usize>]) -> f64 {
    let (mut sum, mut n) = (0.0, 0);
    for r in ranges {
        for s in &x[r.clone()] {
            sum += f64::from(*s).powi(2);
            n += 1;
        }
    }
    sum / n as f64
}

fn db(ratio: f64) -> f64 {
    10.0 * ratio.log10()
}

/// `output` moved earlier by `lag`, padded with silence to `len`.
fn shifted(output: &[f32], lag: usize, len: usize) -> Vec<f32> {
    let mut x: Vec<f32> = output[lag.min(output.len())..].to_vec();
    x.resize(len, 0.0);
    x
}

/// The lag (in samples) at which `output` best matches `reference`.
fn lag_of(output: &[f32], reference: &[f32]) -> usize {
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
fn si_sdr(estimate: &[f32], reference: &[f32]) -> f64 {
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

struct Scores {
    /// Noise taken out where there's no speech, in dB.
    noise_removed: f64,
    /// SI-SDR of the output, and of the input, against the clean speech.
    si_sdr: f64,
    si_sdr_before: f64,
}

fn score(output: &[f32]) -> Scores {
    let (noisy, clean) = (fixture("keyboard-noisy.wav"), fixture("keyboard-clean.wav"));
    let aligned = shifted(output, lag_of(output, &clean), clean.len());
    let quiet = noise_only(clean.len());
    Scores {
        noise_removed: db(power(&noisy, &quiet) / power(&aligned, &quiet)),
        si_sdr: si_sdr(&aligned, &clean),
        si_sdr_before: si_sdr(&noisy, &clean),
    }
}

fn run(suppressor: &mut dyn Suppressor, input: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0; input.len()];
    for (i, o) in input.chunks(FRAME).zip(out.chunks_mut(FRAME)) {
        suppressor.process(i, o);
    }
    out
}

#[test]
fn dfn3_takes_the_keyboard_out_of_the_pauses_and_keeps_the_speech() {
    let _heavy = heavy();
    let mut dfn3 = Dfn3::load().unwrap();
    let s = score(&run(&mut dfn3, &fixture("keyboard-noisy.wav")));
    eprintln!(
        "DFN3: {:.1} dB of noise removed, SI-SDR {:.1} dB (input {:.1} dB)",
        s.noise_removed, s.si_sdr, s.si_sdr_before
    );
    assert!(s.noise_removed >= 30.0, "{:.1} dB", s.noise_removed);
    assert!(s.si_sdr >= s.si_sdr_before + 12.0, "{:.1} dB", s.si_sdr);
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

/// Feeds `audio` to `processor` in 10 ms frames at `rate`, at real time, in place.
/// Allocates nothing itself.
fn paced(processor: &mut CaptureNoise, audio: &mut [f32], rate: usize) {
    let frame = rate / 100;
    let start = Instant::now();
    for (k, chunk) in audio.chunks_mut(frame).enumerate() {
        let due = start + Duration::from_millis(10 * k as u64);
        thread::sleep(due.saturating_duration_since(Instant::now()));
        processor.process_frame(chunk);
    }
}

fn offloaded_dfn3() -> Offloaded {
    Offloaded::start(|| Ok(Box::new(Dfn3::load()?))).unwrap()
}

#[test]
fn strong_runs_dfn3_in_libwebrtcs_capture_hook_at_real_time() {
    let _heavy = heavy();
    let (processor, control) = CaptureNoise::new(false);
    control.offer_dfn3(Ok(offloaded_dfn3()));
    control.want(true);
    let mut apm = AudioProcessingModule::new(false, false, false, false);
    apm.capture_post_processor().set(Box::new(processor));

    let noisy = fixture("keyboard-noisy.wav");
    let mut out: Vec<f32> = Vec::with_capacity(noisy.len());
    let start = Instant::now();
    for (k, chunk) in noisy.chunks(FRAME).enumerate() {
        let due = start + Duration::from_millis(10 * k as u64);
        thread::sleep(due.saturating_duration_since(Instant::now()));
        let mut pcm: Vec<i16> = chunk.iter().map(|s| *s as i16).collect();
        apm.process_stream(&mut pcm, 48_000, 1).unwrap();
        out.extend(pcm.iter().map(|s| f32::from(*s)));
    }
    assert_eq!(
        control.running(),
        Running::Dfn3,
        "no fallback on this machine"
    );
    let s = score(&out);
    eprintln!(
        "DFN3 in the hook, at real time: {:.1} dB of noise removed, SI-SDR {:.1} dB",
        s.noise_removed, s.si_sdr
    );
    assert!(s.noise_removed >= 30.0, "{:.1} dB", s.noise_removed);
    assert!(s.si_sdr >= s.si_sdr_before + 12.0, "{:.1} dB", s.si_sdr);
}

#[test]
fn off_and_standard_leave_the_audio_as_it_is() {
    let (mut processor, control) = CaptureNoise::new(false);
    control.offer_dfn3(Ok(offloaded_dfn3()));
    let noisy = fixture("keyboard-noisy.wav");
    let mut out = noisy[..FRAME * 20].to_vec();
    for chunk in out.chunks_mut(FRAME) {
        processor.process_frame(chunk);
    }
    assert_eq!(out, &noisy[..FRAME * 20]);
    assert_eq!(control.running(), Running::Bypass);
}

/// Takes `wait` per frame, as a machine too slow for it would.
struct Slow(Duration);

impl Suppressor for Slow {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        thread::sleep(self.0);
        output.copy_from_slice(input);
    }

    fn delay(&self) -> usize {
        0
    }
}

#[test]
fn dfn3_too_slow_for_the_machine_falls_back_to_rnnoise_then_to_standard() {
    let _heavy = heavy();
    let (processor, control) = CaptureNoise::new(false);
    let mut processor = processor.with_light(Box::new(Slow(Duration::from_millis(5))));
    control.offer_dfn3(Offloaded::start(|| {
        Ok(Box::new(Slow(Duration::from_millis(25))))
    }));
    control.want(true);
    let noisy = fixture("keyboard-noisy.wav");

    // What runs, frame by frame, until it changes no more.
    let mut seen = vec![];
    let start = Instant::now();
    for (k, chunk) in noisy[..FRAME * 40].to_vec().chunks_mut(FRAME).enumerate() {
        let due = start + Duration::from_millis(10 * k as u64);
        thread::sleep(due.saturating_duration_since(Instant::now()));
        processor.process_frame(chunk);
        if seen.last() != Some(&control.running()) {
            seen.push(control.running());
        }
    }
    assert_eq!(
        seen,
        [Running::Dfn3, Running::Rnnoise, Running::GaveUp],
        "DFN3 came back late too often; then the light one ran over its budget too"
    );
    let mut out = noisy[..FRAME].to_vec();
    processor.process_frame(&mut out);
    assert_eq!(out, &noisy[..FRAME], "given up, the audio passes");

    // Asked for again (Strong chosen anew): another chance.
    control.want(false);
    control.want(true);
    assert_eq!(control.running(), Running::Starting);
    let mut out = noisy[..FRAME].to_vec();
    processor.process_frame(&mut out);
    assert_ne!(control.running(), Running::GaveUp);
}

#[test]
fn a_16_khz_headset_gets_rnnoise_through_resampling() {
    let _heavy = heavy();
    let (mut processor, control) = CaptureNoise::new(false);
    control.offer_dfn3(Ok(offloaded_dfn3()));
    control.want(true);
    processor.initialize(16_000, 1);
    // The fixture at 16 kHz (every third sample: it has little above 8 kHz).
    let noisy: Vec<f32> = fixture("keyboard-noisy.wav")
        .into_iter()
        .step_by(3)
        .collect();
    let mut out = noisy.clone();
    for chunk in out.chunks_mut(160) {
        processor.process_frame(chunk);
    }
    assert_eq!(control.running(), Running::Rnnoise, "DFN3 is 48 kHz only");
    // Its first second, after 300 ms: the keyboard alone.
    let quiet = 4_800..16_000;
    let removed =
        db(power(&noisy, std::slice::from_ref(&quiet)) / power(&out, std::slice::from_ref(&quiet)));
    eprintln!("RNNoise at 16 kHz: {removed:.1} dB of noise removed");
    assert!(removed >= 15.0, "{removed:.1} dB");
}

#[test]
fn a_capture_rate_it_cant_resample_gives_up_and_passes_the_audio() {
    let (mut processor, control) = CaptureNoise::new(false);
    control.want(true);
    processor.initialize(44_100, 1);
    let mut frame = vec![100.0; 441];
    processor.process_frame(&mut frame);
    assert_eq!(control.running(), Running::GaveUp);
    assert!(frame.iter().all(|s| *s == 100.0));
}

#[test]
fn other_channels_get_the_first_ones_result() {
    let (mut processor, control) = CaptureNoise::new(false);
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
    let (processor, control) = CaptureNoise::new(true);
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

/// Feeds `frames` frames of `audio` (silence if `None`) at real time; returns the
/// loudest sample that came out.
fn loudest_out(processor: &mut CaptureNoise, audio: Option<&[f32]>, frames: usize) -> f32 {
    let mut loudest = 0.0f32;
    let start = Instant::now();
    for k in 0..frames {
        let due = start + Duration::from_millis(10 * k as u64);
        thread::sleep(due.saturating_duration_since(Instant::now()));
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
    let _heavy = heavy();
    // Talking, which every suppressor lets through.
    let noisy = fixture("keyboard-noisy.wav")[60_000..].to_vec();
    for dfn3 in [true, false] {
        let (mut processor, control) = CaptureNoise::new(false);
        if dfn3 {
            control.offer_dfn3(Ok(offloaded_dfn3()));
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
        thread::sleep(Duration::from_millis(300));
        let after_gap = loudest_out(&mut processor, None, 10);
        assert_eq!(control.running(), ran);
        assert!(after_gap < NOTHING, "{ran:?} after a gap: {after_gap}");
    }
}

/// Counts allocations made on threads that ask it to, and says where the first was.
#[allow(unsafe_code)]
mod counting {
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
    pub(super) fn during(f: impl FnOnce()) -> (usize, Option<String>) {
        COUNT.with(|c| c.set(Some(0)));
        f();
        let count = COUNT.with(|c| c.replace(None)).unwrap_or(0);
        (count, FIRST.with(|f| f.borrow_mut().take()))
    }
}

#[test]
fn the_audio_threads_side_never_allocates() {
    let _heavy = heavy();
    for rate in [48_000usize, 16_000] {
        let (mut processor, control) = CaptureNoise::new(true);
        control.offer_dfn3(Ok(offloaded_dfn3()));
        control.want(true);
        processor.initialize(rate as i32, 1);
        let noisy: Vec<f32> = fixture("keyboard-noisy.wav")
            .into_iter()
            .step_by(48_000 / rate)
            .collect();
        // Warm up: the gain's module sets itself up on its first frame.
        paced(&mut processor, &mut noisy[..rate / 100 * 30].to_vec(), rate);
        let mut rest = noisy[rate / 100 * 30..rate / 100 * 130].to_vec();
        let (allocations, first) = counting::during(|| paced(&mut processor, &mut rest, rate));
        let running = control.running();
        assert!(
            matches!(running, Running::Dfn3 | Running::Rnnoise),
            "{rate}: {running:?}"
        );
        assert_eq!(
            allocations,
            0,
            "{rate} Hz ({running:?}); the first:\n{}",
            first.unwrap_or_default()
        );
    }
}

#[test]
fn a_model_handed_over_mid_call_is_picked_up_at_the_next_frame() {
    let (mut processor, control) = CaptureNoise::new(false);
    control.want(true);
    let mut frame = vec![0.0; FRAME];
    processor.process_frame(&mut frame);
    assert_eq!(control.running(), Running::Rnnoise, "no model yet");
    control.offer_dfn3(Ok(offloaded_dfn3()));
    processor.process_frame(&mut frame);
    assert_eq!(control.running(), Running::Dfn3);
}

#[test]
fn while_dfn3_loads_rnnoise_stands_in_as_strong_and_then_dfn3_takes_over() {
    let _heavy = heavy();
    let (mut processor, control) = CaptureNoise::new(false);
    control.want(true);
    control.load_dfn3();
    let mut frame = vec![0.0; FRAME];
    processor.process_frame(&mut frame);
    assert_eq!(
        control.running(),
        Running::Starting,
        "not a fallback: it's coming"
    );
    let start = Instant::now();
    while control.running() != Running::Dfn3 {
        assert!(
            start.elapsed() < Duration::from_secs(10),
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
    let _heavy = heavy();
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
    control.offer_dfn3(Ok(offloaded_dfn3()));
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
