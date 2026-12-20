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
//! On a clock that stands still ([`TestClock::still`]), so DFN3's results are always
//! waited for: what this measures is the chain's delay, not whether a machine keeps up
//! (that's `tests.rs`'s hardware checks). `cargo test -p yapp-media-livekit --lib
//! delay_tests -- --nocapture` prints the table.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use livekit::webrtc::native::apm::AudioProcessingModule;
use yapp_client_core::call::NoiseSuppression;

use super::clock::TestClock;
use super::tests::offloaded_dfn3;
use super::{CaptureNoise, Running, chain};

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

/// Each measured burst's delay through `process`, in samples.
fn delays(mut process: Chain) -> Vec<f64> {
    let frames = (WARM_UP + MEASURED) * BURSTS.every;
    let mut onsets = Onsets::default();
    let mut heard = vec![];
    let mut frame = vec![0i16; FRAME];
    for n in 0..frames {
        BURSTS.fill(n as u64, &mut frame);
        process(&mut frame);
        if let Some(i) = onsets.feed(&frame) {
            heard.push(n * FRAME + i);
        }
    }
    (WARM_UP..WARM_UP + MEASURED)
        .map(|k| {
            let said = BURSTS.onset(k);
            let next = BURSTS.start(k + 1).min(frames * FRAME);
            let at = heard
                .iter()
                .find(|&&at| at >= said && at < next)
                .unwrap_or_else(|| panic!("burst {k} comes out (heard at {heard:?})"));
            (at - said) as f64
        })
        .collect()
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

/// Our processor alone, as a headless call runs it.
fn headless_chain(preset: NoiseSuppression) -> Chain {
    let ml = chain(preset).ml;
    let clock = TestClock::still();
    let (mut processor, control) = CaptureNoise::with_clock(false, clock.clone());
    if ml {
        control.offer_dfn3(Ok(offloaded_dfn3(clock)));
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

#[test]
fn each_presets_delay_measured_by_onset() {
    use NoiseSuppression::{Off, Standard, Strong};
    let mut rows = vec![];
    for (kind, make) in [
        ("device", device_chain as fn(NoiseSuppression) -> Chain),
        ("headless", headless_chain),
    ] {
        for preset in [Off, Standard, Strong] {
            let readings: Vec<f64> = delays(make(preset)).into_iter().map(ms).collect();
            let summary = Summary::of(&readings).unwrap();
            println!(
                "{kind:<8} {preset:<8?} median {:5.2} ms, {:5.2}–{:5.2} ms over {} bursts",
                summary.median, summary.min, summary.max, summary.count
            );
            rows.push((kind, preset, summary));
        }
    }
    let median = |kind: &str, preset| {
        rows.iter()
            .find(|(k, p, _)| *k == kind && *p == preset)
            .unwrap()
            .2
            .median
    };
    // Headless Off and Standard send the audio as it is.
    assert_eq!(median("headless", Off), 0.0);
    assert_eq!(median("headless", Standard), 0.0);
    // Strong: DFN3's 30 ms (its window and look-ahead, `Dfn3::delay`) and the 10 ms its
    // hand-over adds (`noise/offload`), give or take where the vowel comes through.
    for kind in ["device", "headless"] {
        let strong = median(kind, Strong);
        assert!(
            (35.0..=50.0).contains(&strong),
            "{kind} Strong: {strong:.2} ms"
        );
    }
}
