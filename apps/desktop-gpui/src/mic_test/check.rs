//! "Check my mic" from start to end, apart from the devices: record a few seconds, hand
//! the clip over to be played, and back to listening. A call starting cancels it, and
//! what was recorded is thrown away.

use std::time::Duration;

use super::clip::{Clip, Recording};

#[derive(Debug, Default)]
enum Phase {
    #[default]
    Idle,
    Recording(Recording),
    Playing,
}

#[derive(Debug, Default)]
pub struct Checker {
    phase: Phase,
}

impl Checker {
    /// Start recording `length` at `rate`. Ignored (returns `false`) while a check runs.
    pub fn start(&mut self, rate: u32, length: Duration) -> bool {
        if !self.is_idle() {
            return false;
        }
        self.phase = Phase::Recording(Recording::new(rate, length));
        true
    }

    /// Mono samples heard while recording. Returns the clip once it's full; the check
    /// then plays it until [`Checker::played`].
    pub fn hear(&mut self, mono: &[f32]) -> Option<Clip> {
        let Phase::Recording(recording) = &mut self.phase else {
            return None;
        };
        recording.push(mono, 1);
        if !recording.is_full() {
            return None;
        }
        match std::mem::replace(&mut self.phase, Phase::Playing) {
            Phase::Recording(full) => Some(full.into_clip()),
            _ => None,
        }
    }

    /// The clip finished playing (or couldn't be).
    pub fn played(&mut self) {
        if matches!(self.phase, Phase::Playing) {
            self.phase = Phase::Idle;
        }
    }

    /// Stop the check and throw away what was recorded.
    pub fn cancel(&mut self) {
        self.phase = Phase::Idle;
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.phase, Phase::Idle)
    }

    /// While recording: how far along, from 0 to 1.
    pub fn progress(&self) -> Option<f32> {
        match &self.phase {
            Phase::Recording(r) => Some(r.progress()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn it_records_then_hands_over_the_clip_once() {
        let mut check = Checker::default();
        assert!(check.is_idle());
        assert!(check.start(4, SECOND));
        assert!(check.progress().is_some());
        assert_eq!(check.hear(&[0.1, 0.2]), None);
        assert_eq!(check.progress(), Some(0.5));
        let clip = check.hear(&[0.3, 0.4, 0.5]).expect("full: the clip");
        assert_eq!(clip.samples, [0.1, 0.2, 0.3, 0.4]);
        assert!(!check.progress().is_some() && !check.is_idle(), "playing");
        assert_eq!(check.hear(&[0.6]), None, "only once");
        check.played();
        assert!(check.is_idle());
    }

    #[test]
    fn a_second_start_waits_for_the_first_to_end() {
        let mut check = Checker::default();
        assert!(check.start(4, SECOND));
        assert!(!check.start(4, SECOND));
        let _ = check.hear(&[0.0; 4]);
        assert!(!check.start(4, SECOND), "still playing");
    }

    #[test]
    fn cancelling_throws_away_the_recording() {
        let mut check = Checker::default();
        check.start(4, SECOND);
        let _ = check.hear(&[0.1, 0.2, 0.3]);
        check.cancel();
        assert!(check.is_idle());
        assert_eq!(check.hear(&[0.4]), None, "nothing more is kept");
        assert!(check.start(4, SECOND), "a new one starts from nothing");
        assert_eq!(check.progress(), Some(0.0));
    }

    #[test]
    fn cancelling_stops_playing() {
        let mut check = Checker::default();
        check.start(1, SECOND);
        assert!(check.hear(&[0.1]).is_some());
        check.cancel();
        assert!(check.is_idle());
    }

    #[test]
    fn sound_heard_while_not_recording_is_ignored() {
        let mut check = Checker::default();
        assert_eq!(check.hear(&[0.5; 100]), None);
        assert!(check.is_idle());
    }
}
