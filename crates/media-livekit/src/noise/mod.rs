//! Noise suppression in calls (M2a slice 10; research: docs/research/noise-suppression.md).
//!
//! Each preset is a chain ([`chain`]):
//! - **Off**: nothing removes noise. Echo cancellation and gain control stay on.
//! - **Standard**: libwebrtc's own suppressor, in the device module's audio processing,
//!   as before this slice.
//! - **Strong**: DeepFilterNet3 ([`dfn3`]) on what the microphone captured, after echo
//!   cancellation, then gain control. It runs in our [`CaptureNoise`], which sits in
//!   libwebrtc's capture post-processing hook (third_party/README.md). That hook comes
//!   after libwebrtc's own gain control, so for Strong that is turned off and
//!   [`gain::Gain`] runs after the model instead: gain before the model would lift the
//!   noise it then has to fight.
//!
//! Strong falls back to RNNoise ([`rnnoise`], a Standard-class suppressor) where DFN3
//! can't run well: capture below 48 kHz (a Bluetooth headset in call mode), or frames that
//! keep coming back late ([`budget`]). If even RNNoise keeps running over its budget, the
//! processor stops and libwebrtc's suppressor takes over: Standard proper. Either
//! way the call reports Standard as what runs, and why
//! ([`yapp_client_core::call::NoiseFallback`]); the log says so at info. Too slow is the
//! one fallback that can pass (a busy moment, a build), so after it the processor tries
//! DFN3 again after a cool-down: 30 s, doubling each time it falls back again, up to five
//! minutes (`processor::COOL_DOWN`).
//!
//! While nobody else is in the call RNNoise stands in too, with DFN3 loaded and at rest
//! ([`NoiseControl::alone`]). That's no fallback and isn't reported as one: DFN3 takes over
//! again with the first frame after somebody came.
//!
//! Real time: DFN3 (tract allocates as it infers) runs on a thread of its own
//! ([`offload`]); the audio thread waits for each frame's own result, spinning for at
//! most 4 ms (DFN3 takes about half a millisecond), so nothing is added to DFN3's 30 ms.
//! A frame whose result isn't back in time goes out as a stand-in at the suppressor's
//! level, never as the raw microphone; the call counts those ([`frames`]) for its report. That thread runs at
//! the highest priority a program gets without privileges (time-critical on Windows, as
//! libwebrtc's audio threads; the top of the normal range on macOS; on Linux, normal):
//! at normal priority, every core busy (a game) kept it from its frame. RNNoise, the
//! resamplers and the gain run in place. Per frame, the capture thread doesn't allocate
//! (a test counts) and takes no lock of ours. What it does do, knowingly:
//! - takes the hook's lock in libwebrtc's glue (`third_party/README.md`), which
//!   elsewhere is only held to swap a processor in or out;
//! - wakes DFN3's thread (`unpark`: a non-blocking syscall when that thread sleeps,
//!   as it does between frames);
//! - spins for at most 4 ms a frame, waiting for DFN3's result (about half a
//!   millisecond as a rule: an estimated 5% of a core during a call);
//! - allocates when the capture format changes (the resamplers, buffers, and in C++ the
//!   gain's audio processing module, on its first frame and at a new rate).
//!
//! Off the audio thread, a preset change or a fallback sets libwebrtc's part of the
//! chain with a short synchronous call into libwebrtc, under [`CallNoise`]'s lock, on
//! whichever thread applied it (a tokio worker): rare, and quick.
//!
//! Running again after a pause (another preset, a fallback, a gap in capture) starts
//! each suppressor afresh, so nothing from before the pause goes out.
//!
//! A panic in the processor (a bug) is caught in it: that frame goes out as captured,
//! and from then on it reports that it gave up, so the call hands suppression and gain
//! back to libwebrtc (Standard) instead of sending the raw microphone as Strong.
//!
//! Headless calls (bots, tests) have no audio processing module: their audio goes
//! through [`CaptureNoise`] directly, so Strong runs the same model there; Off and
//! Standard send the audio as it is.

mod budget;
mod call;
#[cfg(test)]
mod click_tests;
pub(crate) mod clock;
#[cfg(test)]
mod delay_tests;
pub(crate) mod dfn3;
mod frames;
mod gain;
pub(crate) mod monitor;
mod offload;
mod processor;
pub(crate) mod resample;
mod rnnoise;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use call::{CallNoise, SetChain};
pub(crate) use processor::{CaptureNoise, NoiseControl, Running};
use yapp_client_core::call::NoiseSuppression;

/// The audio's rate the models work at, and their frame: 10 ms.
pub(crate) const RATE: u32 = 48_000;
pub(crate) const FRAME: usize = (RATE / 100) as usize;

/// One noise suppressor, fed 10 ms frames of 48 kHz mono scaled as 16-bit PCM
/// (-32768.0 to 32767.0), as libwebrtc's audio buffers hold them. Not `Send`: DFN3's
/// tract state isn't, so it is made and run on one thread ([`offload`]).
pub(crate) trait Suppressor {
    /// `input` and `output` are [`FRAME`] samples long.
    fn process(&mut self, input: &[f32], output: &mut [f32]);

    /// How far behind its input its output is, in samples.
    fn delay(&self) -> usize;

    /// Forgets the audio it has seen, so what comes out next is only from what goes in
    /// next: when it runs again after a pause. Without allocating.
    fn reset(&mut self) {}
}

/// What a preset turns on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chain {
    /// libwebrtc's suppressor, in the device module's audio processing.
    pub webrtc_noise_suppression: bool,
    /// libwebrtc's gain control there, which runs before our processor.
    pub webrtc_gain_control: bool,
    /// Our suppressor, then our gain control, after echo cancellation.
    pub ml: bool,
}

pub(crate) fn chain(preset: NoiseSuppression) -> Chain {
    match preset {
        NoiseSuppression::Off => Chain {
            webrtc_noise_suppression: false,
            webrtc_gain_control: true,
            ml: false,
        },
        NoiseSuppression::Standard => Chain {
            webrtc_noise_suppression: true,
            webrtc_gain_control: true,
            ml: false,
        },
        NoiseSuppression::Strong => Chain {
            webrtc_noise_suppression: false,
            webrtc_gain_control: false,
            ml: true,
        },
    }
}

/// What runs for `preset` while the processor is `running`: Standard for a fallback.
/// Strong otherwise, also before the first frame (or briefly while switching to it).
pub(crate) fn active(preset: NoiseSuppression, running: Running) -> NoiseSuppression {
    match (preset, running) {
        (NoiseSuppression::Strong, Running::Rnnoise | Running::GaveUp) => {
            NoiseSuppression::Standard
        }
        (other, _) => other,
    }
}

/// The chain that runs for `preset` while the processor is `running`: after the
/// processor gave up, Standard's.
pub(crate) fn chain_running(preset: NoiseSuppression, running: Running) -> Chain {
    if preset == NoiseSuppression::Strong && running == Running::GaveUp {
        chain(NoiseSuppression::Standard)
    } else {
        chain(preset)
    }
}

#[cfg(test)]
mod chain_tests {
    use super::*;

    #[test]
    fn each_preset_maps_to_its_chain() {
        let off = chain(NoiseSuppression::Off);
        assert!(
            !off.webrtc_noise_suppression && !off.ml,
            "off removes nothing"
        );
        assert!(off.webrtc_gain_control, "but still levels the voice");

        let standard = chain(NoiseSuppression::Standard);
        assert!(standard.webrtc_noise_suppression && !standard.ml);
        assert!(standard.webrtc_gain_control);

        let strong = chain(NoiseSuppression::Strong);
        assert!(strong.ml, "the model runs");
        assert!(
            !strong.webrtc_noise_suppression,
            "on the raw capture, not after libwebrtc's suppressor"
        );
        assert!(
            !strong.webrtc_gain_control,
            "gain comes after the model, not before it"
        );
    }

    #[test]
    fn strong_shows_as_standard_while_a_fallback_runs() {
        use NoiseSuppression::*;
        assert_eq!(active(Strong, Running::Dfn3), Strong);
        assert_eq!(active(Strong, Running::Starting), Strong);
        assert_eq!(active(Strong, Running::Resting), Strong);
        assert_eq!(active(Strong, Running::Rnnoise), Standard);
        assert_eq!(active(Strong, Running::GaveUp), Standard);
        assert_eq!(active(Off, Running::Bypass), Off);
        assert_eq!(active(Standard, Running::Bypass), Standard);
        assert_eq!(
            chain_running(Strong, Running::GaveUp),
            chain(Standard),
            "given up: libwebrtc's suppressor takes over"
        );
        assert_eq!(chain_running(Strong, Running::Rnnoise), chain(Strong));
    }
}
