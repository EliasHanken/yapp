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

    /// Silence pushes out what it held (a frame, its window's overlap, the pitch
    /// filter's past): after six frames (0.2 ms) what is left is below -85 dBFS.
    fn reset(&mut self) {
        let (silence, mut out) = ([0.0; FRAME], [0.0; FRAME]);
        for _ in 0..6 {
            self.0.process_frame(&mut out, &silence);
        }
    }
}
