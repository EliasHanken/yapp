//! DeepFilterNet3 (Schröter et al., 2023) through tract: the Strong preset's model.
//!
//! The model is compiled in (`models/`, 8 MB) and set up in about 60 ms, off the audio
//! path. It runs the whole network on every frame: libDF's default skips stages or
//! zeroes frames by its own SNR estimate per frame, which cost about 1 PESQ in the
//! research (VoiceBank-DEMAND 3.17 down to 2.07). Its output is 30 ms behind its input.
//! tract allocates as it infers, so this runs on a thread of its own ([`super::offload`]).

use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{ArrayView2, ArrayViewMut2};

use super::{FRAME, RATE, Suppressor};

/// The model: DeepFilterNet3's ONNX export, as published (models/README.md).
pub(crate) static MODEL: &[u8] = include_bytes!("../../models/DeepFilterNet3_onnx.tar.gz");

/// How far behind its input its output is, in samples: libDF's (fft_size - hop) +
/// lookahead * hop, 480 + 2 * 480.
pub(super) const DELAY: usize = 3 * FRAME;

/// Frames of silence that flush the model ([`Suppressor::reset`]): more than its
/// look-ahead and deep-filter order (2 and 5) together.
const RESET_FRAMES: usize = 10;

/// Never take more than this away, in dB: 100 is no limit.
const ATTENUATION_LIMIT_DB: f32 = 100.0;

/// How hard libDF's post-filter works (0 is off): it turns down further what the model
/// already turned down, and leaves what it kept. 0.02, libDF's own default, takes 9 dB
/// more of a real keyboard out of the pauses (45 to 54 dB, 24 clips) and keeps the
/// speech as it was (SI-SDR within 0.1 dB). 0.1 takes 4 dB more and costs up to 0.2 dB
/// of SI-SDR (docs/research/noise-suppression.md, "Key clicks").
const POST_FILTER_BETA: f32 = 0.02;

pub(crate) struct Dfn3 {
    model: DfTract,
    /// The frame scaled to -1..1, as the model wants it, and its output.
    input: Vec<f32>,
    output: Vec<f32>,
}

impl Dfn3 {
    /// Sets the model up (about 60 ms, and 50 MB at peak): not on the audio thread.
    pub(crate) fn load() -> Result<Self, String> {
        Dfn3::set_up(POST_FILTER_BETA)
    }

    /// [`Self::load`] with the post-filter at `beta` (0 is off), to compare.
    #[cfg(test)]
    pub(crate) fn load_with_post_filter(beta: f32) -> Result<Self, String> {
        Dfn3::set_up(beta)
    }

    fn set_up(post_filter_beta: f32) -> Result<Self, String> {
        let params = DfParams::from_bytes(MODEL).map_err(|e| format!("reading the model: {e}"))?;
        // Thresholds that make every stage run on every frame.
        let runtime = RuntimeParams::default_with_ch(1)
            .with_atten_lim(ATTENUATION_LIMIT_DB)
            .with_post_filter(post_filter_beta)
            .with_thresholds(-100.0, 100.0, 100.0);
        let model =
            DfTract::new(params, &runtime).map_err(|e| format!("setting the model up: {e}"))?;
        if model.hop_size != FRAME || model.sr != RATE as usize {
            return Err(format!(
                "the model works in {} samples at {} Hz, not 10 ms at 48 kHz",
                model.hop_size, model.sr
            ));
        }
        Ok(Dfn3 {
            model,
            input: vec![0.0; FRAME],
            output: vec![0.0; FRAME],
        })
    }
}

impl Suppressor for Dfn3 {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        for (scaled, s) in self.input.iter_mut().zip(input) {
            *scaled = s / 32_768.0;
        }
        let ran = match (
            ArrayView2::from_shape((1, FRAME), &self.input),
            ArrayViewMut2::from_shape((1, FRAME), &mut self.output),
        ) {
            (Ok(noisy), Ok(enhanced)) => self.model.process(noisy, enhanced).is_ok(),
            _ => false,
        };
        if ran {
            for (out, s) in output.iter_mut().zip(&self.output) {
                *out = s * 32_768.0;
            }
        } else {
            // Shouldn't happen with a model that loaded; pass the audio rather than
            // drop it.
            output.copy_from_slice(input);
        }
    }

    fn delay(&self) -> usize {
        DELAY
    }

    /// Silence through the whole network pushes out what its buffers held (the
    /// window's overlap, the look-ahead, the deep filter's past frames): about 3 ms.
    /// libDF has no reset of its own that covers the model's state.
    fn reset(&mut self) {
        let silence = [0.0; FRAME];
        let mut out = [0.0; FRAME];
        for _ in 0..RESET_FRAMES {
            self.process(&silence, &mut out);
        }
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    #[test]
    fn the_compiled_in_model_is_the_published_one() {
        let digest = Sha256::digest(MODEL);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex, "c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616",
            "models/README.md says where it's from"
        );
    }
}
