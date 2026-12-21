//! What each noise suppression preset adds to mouth-to-ear delay, measured: the delay
//! rig's bursts (tests/support/onset.rs) through each preset's chain, the onsets out
//! against the onsets in, to the sample (Fast voice slice 1,
//! docs/plans/2026-12-20-fast-voice.md, "Measurement"). No call and no devices.
//!
//! Two kinds of chain, as calls run them:
//! - **Device calls**: libwebrtc's audio processing as each preset sets it (echo
//!   cancellation always; its suppressor for Standard; its gain control for Off and
//!   Standard), with our processor in its capture hook (Strong: DFN3, then our gain).
//!   A standalone audio processing module, as `tests.rs` uses; the device module's
//!   own may be configured a little differently (to verify when it matters).
//! - **Headless calls** (bots, and tests/mouth_to_ear.rs): our processor alone. Off and
//!   Standard send the audio as it is there.
//!
//! The delay is read as the rig over LiveKit reads it: where the vowel's first loud
//! sample comes out. A filter that reshapes the rising edge could move that without
//! delaying the sound, so where noise gets through (all but Strong, which takes it
//! out), white-noise bursts check it by cross-correlation: the lag at which the whole
//! waveform out best matches the one in. The test asserts the two agree within 1 ms.
//!
//! Strong takes noise out, so its own chain has no cross-correlation check. Its
//! hand-over (DFN3's thread and the audio thread waiting for each frame's result) is
//! checked apart: with a model that only delays by DFN3's 30 ms, the chain must read
//! exactly 30 ms both ways, nothing added (Fast voice slice 4 took out the 10 ms the
//! hand-over used to add).
//!
//! On a clock that stands still ([`TestClock::still`]), so DFN3's results are always
//! waited for: what this measures is the chain's delay, not whether a machine keeps up
//! (that's `tests.rs`'s hardware checks). `cargo test -p yapp-media-livekit --lib
//! delay_tests -- --nocapture` prints the table. The presets' cost that Settings shows
//! ([`NoiseSuppression::added_delay`]) is checked against it here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use livekit::webrtc::native::apm::AudioProcessingModule;
use yapp_client_core::call::NoiseSuppression;

use super::clock::TestClock;
use super::offload::Offloaded;
use super::tests::offloaded_dfn3;
use super::{CaptureNoise, Running, Suppressor, chain};

#[path = "../../tests/support/onset.rs"]
mod onset;

use onset::{Bursts, FRAME, Onsets, Summary, ms};

/// A burst every half second, 100 ms long, as tests/mouth_to_ear.rs sends them.
const BURSTS: Bursts = Bursts {
    every: 50,
    length: 10,
};
/// Bursts not measured (gain control and the suppressors start from nothing), and
/// bursts measured.
const WARM_UP: usize = 2;
const MEASURED: usize = 6;

/// How a chain processes one 10 ms frame, in place.
type Chain = Box<dyn FnMut(&mut [i16])>;

/// The longest delay looked for by cross-correlation, in samples (54 ms).
const LONGEST: usize = 2_600;

/// What `process` makes of `input`, frame by frame.
fn through(process: &mut Chain, input: &[i16]) -> Vec<i16> {
    let mut out = input.to_vec();
    for frame in out.chunks_mut(FRAME) {
        process(frame);
    }
    out
}

/// The rig's bursts: the vowel, for as long as is measured.
fn vowels() -> Vec<i16> {
    let frames = (WARM_UP + MEASURED) * BURSTS.every;
    let mut audio = vec![0i16; frames * FRAME];
    for (n, frame) in audio.chunks_mut(FRAME).enumerate() {
        BURSTS.fill(n as u64, frame);
    }
    audio
}

/// The same bursts, each white noise instead of the vowel (seeded: the same every run).
fn noises() -> Vec<i16> {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut audio = vowels();
    for (i, s) in audio.iter_mut().enumerate() {
        let k = i / (BURSTS.every * FRAME);
        let start = BURSTS.start(k);
        if i >= start && i - start < BURSTS.length * FRAME {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let uniform = (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
            // In range: |uniform| < 1.
            *s = (uniform * 8_000.0) as i16;
        }
    }
    audio
}

/// Where the measured bursts are.
fn measured() -> Vec<std::ops::Range<usize>> {
    (WARM_UP..WARM_UP + MEASURED)
        .map(|k| BURSTS.start(k)..BURSTS.start(k) + BURSTS.length * FRAME)
        .collect()
}

/// Each measured vowel's onset out against its onset in, in samples.
fn onset_delays(process: &mut Chain) -> Vec<f64> {
    let out = through(process, &vowels());
    let mut onsets = Onsets::default();
    let heard: Vec<usize> = out
        .chunks(FRAME)
        .enumerate()
        .filter_map(|(n, frame)| onsets.feed(frame).map(|i| n * FRAME + i))
        .collect();
    (WARM_UP..WARM_UP + MEASURED)
        .map(|k| {
            let said = BURSTS.onset(k);
            let next = BURSTS.start(k + 1).min(out.len());
            let at = heard
                .iter()
                .find(|&&at| at >= said && at < next)
                .unwrap_or_else(|| panic!("burst {k} comes out (heard at {heard:?})"));
            (at - said) as f64
        })
        .collect()
}

/// The lag, in samples, at which the noise bursts out best match the noise bursts in:
/// the delay of the whole waveform, which a filter reshaping the rising edge can't
/// move. Noise, not the vowel: the vowel repeats every 6.25 ms, so a filter shifting
/// its harmonics' phases moves its correlation peak (tried: it read 4.6 ms over the
/// onset for every part of libwebrtc's processing, the high-pass filter included).
fn correlated_delay(process: &mut Chain) -> f64 {
    let said = noises();
    let out = through(process, &said);
    let bursts = measured();
    let score = |lag: usize| -> i64 {
        bursts
            .iter()
            .flat_map(|r| r.clone())
            .filter(|&i| i + lag < out.len())
            .map(|i| i64::from(said[i]) * i64::from(out[i + lag]))
            .sum()
    };
    let best = |lags: &mut dyn Iterator<Item = usize>| {
        lags.max_by_key(|&lag| score(lag)).expect("some lag")
    };
    // Coarse (every 4 samples), then to the sample around the best.
    let coarse = best(&mut (0..=LONGEST).step_by(4));
    best(&mut (coarse.saturating_sub(4)..=coarse + 4)) as f64
}

/// libwebrtc's audio processing as `preset` sets it in a device call, and our processor
/// in its capture hook.
fn device_chain(preset: NoiseSuppression) -> Chain {
    let set = chain(preset);
    let clock = TestClock::still();
    let (processor, control) = CaptureNoise::with_clock(true, clock.clone());
    if set.ml {
        control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    }
    control.want(set.ml);
    let mut apm = AudioProcessingModule::new(
        true,
        set.webrtc_gain_control,
        true,
        set.webrtc_noise_suppression,
    );
    apm.capture_post_processor().set(Box::new(processor));
    Box::new(move |frame| {
        apm.process_stream(frame, 48_000, 1).unwrap();
        if set.ml {
            assert_eq!(control.running(), Running::Dfn3);
        }
    })
}

/// libwebrtc's audio processing alone, with only these parts on.
fn webrtc_part(echo: bool, high_pass: bool, suppressor: bool) -> Chain {
    let mut apm = AudioProcessingModule::new(echo, false, high_pass, suppressor);
    Box::new(move |frame| apm.process_stream(frame, 48_000, 1).unwrap())
}

/// Our processor alone, as a headless call runs it.
fn headless_chain(preset: NoiseSuppression) -> Chain {
    let clock = TestClock::still();
    let model = chain(preset).ml.then(|| offloaded_dfn3(clock.clone()));
    processor_alone(clock, model)
}

/// Only delays its input, by as much as DFN3 does (its window and look-ahead): DFN3's
/// timing without its suppression, so noise gets through to be cross-correlated.
struct DelayLikeDfn3 {
    line: Vec<f32>,
    at: usize,
}

impl DelayLikeDfn3 {
    const DELAY: usize = 3 * super::FRAME;
}

impl Suppressor for DelayLikeDfn3 {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        for (i, o) in input.iter().zip(output.iter_mut()) {
            *o = self.line[self.at];
            self.line[self.at] = *i;
            self.at = (self.at + 1) % Self::DELAY;
        }
    }

    fn delay(&self) -> usize {
        Self::DELAY
    }
}

/// Strong's hand-over, headless, with [`DelayLikeDfn3`] in DFN3's place.
fn handover_chain() -> Chain {
    let clock = TestClock::still();
    let model = Offloaded::start(clock.clone(), || {
        Ok(Box::new(DelayLikeDfn3 {
            line: vec![0.0; DelayLikeDfn3::DELAY],
            at: 0,
        }))
    })
    .unwrap();
    processor_alone(clock, Some(model))
}

/// Our processor alone, with `model` in DFN3's place for Strong (none: Off).
fn processor_alone(clock: std::sync::Arc<TestClock>, model: Option<Offloaded>) -> Chain {
    let ml = model.is_some();
    let (mut processor, control) = CaptureNoise::with_clock(false, clock);
    if let Some(model) = model {
        control.offer_dfn3(Ok(model));
    }
    control.want(ml);
    let mut scaled = vec![0f32; FRAME];
    Box::new(move |frame| {
        for (f, s) in scaled.iter_mut().zip(frame.iter()) {
            *f = f32::from(*s);
        }
        processor.process_frame(&mut scaled);
        for (s, f) in frame.iter_mut().zip(&scaled) {
            // In range after the clamp.
            *s = f.round().clamp(-32_768.0, 32_767.0) as i16;
        }
        if ml {
            assert_eq!(control.running(), Running::Dfn3);
        }
    })
}

/// What a chain adds, in ms: by the vowel's onset and, where noise gets through, by
/// cross-correlation.
struct Row {
    name: String,
    onset: Summary,
    correlated: Option<f64>,
}

/// `make`'s chain, measured: by cross-correlation too if `correlate` (not for Strong,
/// which takes noise out).
fn measure(name: String, make: &dyn Fn() -> Chain, correlate: bool) -> Row {
    let readings: Vec<f64> = onset_delays(&mut make()).into_iter().map(ms).collect();
    let row = Row {
        name,
        onset: Summary::of(&readings).unwrap(),
        correlated: correlate.then(|| ms(correlated_delay(&mut make()))),
    };
    let correlated = row
        .correlated
        .map_or_else(|| "-".to_owned(), |c| format!("{c:.2} ms"));
    println!(
        "{:<30} onset median {:5.2} ms ({:5.2}–{:5.2}, {} bursts); noise cross-correlation {correlated}",
        row.name, row.onset.median, row.onset.min, row.onset.max, row.onset.count
    );
    row
}

#[test]
fn each_presets_delay_by_onset_checked_by_cross_correlation() {
    use NoiseSuppression::{Off, Standard, Strong};
    let mut rows = vec![];
    for (kind, make) in [
        ("device", device_chain as fn(NoiseSuppression) -> Chain),
        ("headless", headless_chain),
    ] {
        for preset in [Off, Standard, Strong] {
            let name = format!("{kind} {preset:?}");
            rows.push(measure(name, &|| make(preset), preset != Strong));
        }
    }
    // The parts of libwebrtc's processing, each alone.
    for (name, echo, high_pass, suppressor) in [
        ("libwebrtc: echo cancellation", true, false, false),
        ("libwebrtc: high-pass filter", false, true, false),
        ("libwebrtc: suppressor", false, false, true),
    ] {
        let make = || webrtc_part(echo, high_pass, suppressor);
        rows.push(measure(name.into(), &make, true));
    }
    // Strong's hand-over with a model that only delays, as DFN3 does.
    rows.push(measure(
        "Strong hand-over, 30 ms model".into(),
        &handover_chain,
        true,
    ));
    let row = |name: &str| rows.iter().find(|r| r.name == name).unwrap();
    // Headless Off and Standard send the audio as it is.
    for name in ["headless Off", "headless Standard"] {
        assert_eq!(row(name).onset.median, 0.0, "{name}");
        assert_eq!(row(name).correlated, Some(0.0), "{name}");
    }
    // Where both are measured, the onset is the waveform's delay, not a filter
    // reshaping its rising edge: they agree within a millisecond.
    for r in &rows {
        if let Some(correlated) = r.correlated {
            let apart = (r.onset.median - correlated).abs();
            assert!(
                apart < 1.0,
                "{}: onset and cross-correlation {apart:.2} ms apart",
                r.name
            );
        }
    }
    // The hand-over adds nothing to the model's own delay, by both readings.
    let handover = row("Strong hand-over, 30 ms model");
    assert_eq!(handover.onset.median, 30.0, "onset");
    assert_eq!(handover.correlated, Some(30.0), "cross-correlation");
    // Strong: DFN3's 30 ms (its window and look-ahead, `Dfn3::delay`), give or take where
    // the vowel comes through. Before slice 4 its hand-over added 10 ms: 40.00 headless.
    for name in ["device Strong", "headless Strong"] {
        let strong = row(name).onset.median;
        assert!((25.0..=40.0).contains(&strong), "{name}: {strong:.2} ms");
    }
    // What Settings says each preset costs, over Off, is what the device chains measure.
    let off = row("device Off").onset.median;
    for preset in [Off, Standard, Strong] {
        let measured = row(&format!("device {preset:?}")).onset.median - off;
        let said = preset.added_delay().as_secs_f64() * 1e3;
        assert!(
            (measured - said).abs() < 1.0,
            "{preset:?}: Settings says {said} ms, the chain adds {measured:.2} ms"
        );
    }
}
