//! RNNoise (Valin, 2018) in Rust (`nnnoiseless`), with the weights it ships: the fallback
//! for Strong where DFN3 can't run. About as good as libwebrtc's suppressor by PESQ and
//! much stronger on keyboards; 0.03 ms a frame (docs/research/noise-suppression.md).

use nnnoiseless::DenoiseState;

use super::{FRAME, Suppressor};

pub(crate) struct Rnnoise(Box<DenoiseState<'static>>);

impl Rnnoise {
    pub(crate) fn new() -> Self {
        Rnnoise(DenoiseState::new())
    }
}

impl Suppressor for Rnnoise {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        // It takes and gives samples scaled as 16-bit PCM, as we have them.
        self.0.process_frame(output, input);
    }

    fn delay(&self) -> usize {
        FRAME
    }
}
