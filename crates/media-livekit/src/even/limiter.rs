//! Holds back peaks that a boost would clip: someone turned up who suddenly laughs or
//! shouts, before their volume has come down.
//!
//! It has the whole 10 ms frame in hand before any of it plays, so it can start turning
//! down a millisecond before a peak without adding delay. Only a peak in a frame's first
//! millisecond comes too soon for that, and is cut at the ceiling.

/// Never louder than this after a boost: 1 dB below full scale. Audio already louder
/// when it came stays as loud as it came.
pub(super) const CEILING: f32 = 0.891;

/// A frame is held back in this many steps, of 1 ms each.
pub(super) const STEPS: usize = 10;

/// How fast it lets go after a peak, for each step: 0.05 dB, so 50 dB a second. Slow
/// against a voice's own waves (which it would distort), quick against words.
const LET_GO: f32 = 1.005_773;

#[derive(Debug)]
pub(super) struct Limiter {
    /// How far it holds back now, as a gain; 1 when it doesn't.
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Limiter { gain: 1.0 }
    }
}

impl Limiter {
    pub(super) fn is_idle(&self) -> bool {
        self.gain >= 1.0
    }

    /// The gain at each step's edges, for a frame whose steps peak at `peaks` (full
    /// scale is 1) and are then turned up by at most `boosts`.
    pub(super) fn follow(
        &mut self,
        peaks: &[f32; STEPS],
        boosts: &[f32; STEPS],
    ) -> [f32; STEPS + 1] {
        let mut most = [1.0_f32; STEPS + 1];
        for ((most, peak), boost) in most.iter_mut().zip(peaks).zip(boosts) {
            let loudest = peak * boost;
            if loudest > ceiling(*peak) {
                *most = ceiling(*peak) / loudest;
            }
        }
        let mut edges = [self.gain; STEPS + 1];
        for step in 0..STEPS {
            // Low enough for the step that ends here and for the one that starts.
            edges[step + 1] = (edges[step] * LET_GO).min(most[step]).min(most[step + 1]);
        }
        self.gain = edges[STEPS];
        edges
    }
}

/// How loud audio that came peaking at `peak` may play.
pub(super) fn ceiling(peak: f32) -> f32 {
    CEILING.max(peak)
}
