//! What goes out in place of a frame whose result isn't back (issue #114): the input, as
//! far behind as the results, turned down to no louder than the last result was.
//!
//! The raw input must not go out instead: in a pause Strong's output is about -90 dBFS
//! and a quiet room's microphone about -55, so one raw frame is a tick, and a few a
//! second sound like crackling (worse after the gain control that follows). Turned down
//! to the last result's level, a missed frame in a pause is as quiet as the pause, a key
//! click in it too, and one in speech keeps the voice going at about its level. Other
//! stand-ins were weighed:
//! - **the input scaled by how much the suppressor took out of the last frame**: a key
//!   click in the missed frame comes through at the click's level less that (a click
//!   at -6 dBFS in a pause the suppressor turned down by 35 dB goes out at -41 dBFS,
//!   where Strong's own leaves about -54);
//! - **the last result again, faded out**: never louder, but a 10 ms hole in speech,
//!   and a repeated frame is a buzz.
//!
//! Where what goes out switches between a result and a stand-in, the new one starts
//! where the last ended and the difference fades out over [`FADE`]: a short glide, not
//! a step (a step is a click). The waveforms don't match there; the levels do.
//!
//! For the audio thread: no allocation, no lock, a pass or two over the frame.

/// How long the join between a result and a stand-in takes, in samples: 2 ms.
pub(super) const FADE: usize = 96;

pub(super) struct StandIn {
    /// The last result's level (RMS): no stand-in goes out louder. Silence after a
    /// (re)start, until a result is back.
    level: f32,
    /// The last sample that went out, where a switch starts from.
    last: f32,
    /// Whether the last frame was a stand-in.
    standing_in: bool,
}

impl StandIn {
    pub(super) fn new() -> StandIn {
        StandIn {
            level: 0.0,
            last: 0.0,
            standing_in: false,
        }
    }

    /// `output` holds a result, going out. Notes its level, and joins it to a stand-in
    /// before it.
    pub(super) fn result(&mut self, output: &mut [f32]) {
        self.level = rms(output);
        if self.standing_in {
            join(self.last, output);
        }
        self.standing_in = false;
        self.last = output.last().copied().unwrap_or(0.0);
    }

    /// Puts a stand-in for a missing result into `output`: `dry` (the input, as far
    /// behind as the results), turned down to no louder than the last result.
    pub(super) fn missed(&mut self, dry: &[f32], output: &mut [f32]) {
        let level = rms(dry);
        let gain = if level > self.level {
            self.level / level
        } else {
            1.0
        };
        for (o, d) in output.iter_mut().zip(dry) {
            *o = d * gain;
        }
        // Also between stand-ins: each is turned down by its own gain.
        join(self.last, output);
        self.standing_in = true;
        self.last = output.last().copied().unwrap_or(0.0);
    }

    /// Starts afresh: as at the first frame, silence until a result is back.
    pub(super) fn restart(&mut self) {
        *self = StandIn::new();
    }
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Starts `frame` from `from`, the sample before it: the difference fades out over
/// [`FADE`] samples, so the first sample moves a [`FADE`] + 1-th of the way.
fn join(from: f32, frame: &mut [f32]) {
    let Some(first) = frame.first() else {
        return;
    };
    let step = from - first;
    for (i, s) in frame.iter_mut().take(FADE).enumerate() {
        *s += step * (FADE - i) as f32 / (FADE + 1) as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_a_restart_a_stand_in_is_silence_until_a_result_is_back() {
        let mut stand_in = StandIn::new();
        let mut out = [0.0; 8];
        stand_in.result(&mut [500.0; 8]);
        stand_in.restart();
        stand_in.missed(&[300.0; 8], &mut out);
        assert_eq!(out, [0.0; 8]);
    }

    #[test]
    fn a_quieter_input_stands_in_as_it_is() {
        let mut stand_in = StandIn::new();
        let mut result = vec![-200.0; 200];
        stand_in.result(&mut result);
        let mut out = vec![0.0; 200];
        stand_in.missed(&[-100.0; 200], &mut out);
        assert_eq!(out[FADE..], [-100.0; 200][FADE..], "not turned up");
        let first_step = 100.0 / (FADE + 1) as f32;
        assert!(
            (out[0] - (-200.0 + first_step)).abs() < 1e-3,
            "from where the result ended, a short way towards the input: {}",
            out[0]
        );
    }
}
