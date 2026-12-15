//! A gate after DFN3 that turns down what is left of key clicks while no one speaks.
//!
//! DFN3 takes a click over digital silence out completely, but over a microphone's own
//! noise floor, before a word or between sentences, it leaves 17 to 25 dB of it, peaks
//! around -29 dBFS (docs/research/noise-suppression.md, "Key clicks"). DFN3 also says
//! how much speech it hears in each frame (its local SNR estimate, `lsnr`). While that
//! stays below [`Gate::threshold_db`], and for [`Gate::hold`] frames after it last
//! didn't, this turns the frame down further. It opens within a millisecond of speech
//! and closes over a whole frame, so it makes no clicks of its own.

use super::FRAME;

/// How a [`Gate`] is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GateSettings {
    /// DFN3's local SNR, in dB, from which a frame counts as speech.
    pub threshold_db: f32,
    /// Frames it stays open after the last speech: the quiet ends of words and the
    /// gaps between them.
    pub hold: usize,
    /// How far it turns down while closed, in dB.
    pub depth_db: f32,
}

/// Samples it takes to open: 1 ms.
const OPENING: usize = 48;

pub(crate) struct Gate {
    settings: GateSettings,
    /// The gain while closed, from [`GateSettings::depth_db`].
    closed: f32,
    /// Frames left to hold open.
    held: usize,
    /// The gain the last frame ended at.
    gain: f32,
}

impl Gate {
    pub(crate) fn new(settings: GateSettings) -> Gate {
        let closed = 10f32.powf(-settings.depth_db / 20.0);
        Gate {
            settings,
            closed,
            held: 0,
            gain: closed,
        }
    }

    /// Scales one [`FRAME`] of DFN3's output, in place, by whether `lsnr` (DFN3's
    /// estimate for it) says someone speaks. Doesn't allocate.
    pub(crate) fn process(&mut self, lsnr: f32, frame: &mut [f32]) {
        let speaking = lsnr >= self.settings.threshold_db;
        if speaking {
            self.held = self.settings.hold;
        } else {
            self.held = self.held.saturating_sub(1);
        }
        let target = if speaking || self.held > 0 {
            1.0
        } else {
            self.closed
        };
        // Open fast (speech must not lose its start), close over the whole frame.
        let ramp = if target > self.gain {
            OPENING
        } else {
            frame.len().max(1)
        };
        let from = self.gain;
        for (n, s) in frame.iter_mut().enumerate() {
            let along = ((n + 1) as f32 / ramp as f32).min(1.0);
            *s *= from + (target - from) * along;
        }
        self.gain = target;
    }

    /// Closed, as at the start: after a pause, nothing from before counts.
    pub(crate) fn reset(&mut self) {
        self.held = 0;
        self.gain = self.closed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: GateSettings = GateSettings {
        threshold_db: 5.0,
        hold: 3,
        depth_db: 20.0,
    };
    const SPEECH: f32 = 20.0;
    const NOISE: f32 = -15.0;

    fn frame_of(lsnr: f32, gate: &mut Gate) -> Vec<f32> {
        let mut frame = vec![1_000.0; FRAME];
        gate.process(lsnr, &mut frame);
        frame
    }

    #[test]
    fn speech_passes_as_it_is() {
        let mut gate = Gate::new(SETTINGS);
        let _ = frame_of(SPEECH, &mut gate);
        assert!(frame_of(SPEECH, &mut gate).iter().all(|s| *s == 1_000.0));
    }

    #[test]
    fn with_no_one_speaking_what_is_left_goes_down_by_its_depth() {
        let mut gate = Gate::new(SETTINGS);
        let frame = frame_of(NOISE, &mut gate);
        assert!(frame.iter().all(|s| (s - 100.0).abs() < 0.01), "{frame:?}");
    }

    #[test]
    fn it_holds_open_after_speech_then_closes() {
        let mut gate = Gate::new(SETTINGS);
        let _ = frame_of(SPEECH, &mut gate);
        for k in 0..SETTINGS.hold - 1 {
            let frame = frame_of(NOISE, &mut gate);
            assert!(frame.iter().all(|s| *s == 1_000.0), "held, frame {k}");
        }
        let closing = frame_of(NOISE, &mut gate);
        assert!(
            (closing[FRAME - 1] - 100.0).abs() < 0.01,
            "closed by the end"
        );
        let closed = frame_of(NOISE, &mut gate);
        assert!(closed.iter().all(|s| (s - 100.0).abs() < 0.01));
    }

    #[test]
    fn it_opens_within_a_millisecond_and_never_jumps() {
        let mut gate = Gate::new(SETTINGS);
        let _ = frame_of(NOISE, &mut gate);
        let opening = frame_of(SPEECH, &mut gate);
        assert!(opening[OPENING..].iter().all(|s| *s == 1_000.0));
        let mut frames = opening;
        for _ in 0..SETTINGS.hold + 1 {
            frames.extend(frame_of(NOISE, &mut gate));
        }
        let steepest = frames
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(steepest <= 900.0 / OPENING as f32 + 0.01, "{steepest}");
    }

    #[test]
    fn after_a_reset_it_starts_closed() {
        let mut gate = Gate::new(SETTINGS);
        let _ = frame_of(SPEECH, &mut gate);
        gate.reset();
        let frame = frame_of(NOISE, &mut gate);
        assert!(frame.iter().all(|s| (s - 100.0).abs() < 0.01), "{frame:?}");
    }
}
