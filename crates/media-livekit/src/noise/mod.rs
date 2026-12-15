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
//! way the call reports Standard as what runs.
//!
//! Real time: the capture thread never allocates, locks or waits in here. DFN3 (tract
//! allocates as it infers) runs on a thread of its own ([`offload`]), one frame behind:
//! that adds 10 ms to its 30 ms. RNNoise, the resamplers and the gain run in place.
//!
//! Headless calls (bots, tests) have no audio processing module: their audio goes
//! through [`CaptureNoise`] directly, so Strong runs the same model there; Off and
//! Standard send the audio as it is.

mod budget;
mod call;
pub(crate) mod dfn3;
mod gain;
mod offload;
mod processor;
mod resample;
mod rnnoise;
#[cfg(test)]
mod tests;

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
