//! When a suppressor is too slow for this machine: too many frames over budget within a
//! second. One slow frame (the system was busy for a moment) is no reason to give up a
//! better suppressor; several in a second are, as each is audible.

/// Frames per window: one second.
const WINDOW: u32 = 100;
/// Frames over budget a window may have before the suppressor counts as too slow.
const ALLOWED: u32 = 3;

/// Counts frames over budget, in windows of [`WINDOW`] frames.
#[derive(Debug, Default)]
pub(crate) struct Budget {
    seen: u32,
    over: u32,
}

impl Budget {
    /// Notes one frame; returns whether that made the suppressor too slow.
    pub(crate) fn record(&mut self, over_budget: bool) -> bool {
        if self.seen == WINDOW {
            *self = Budget::default();
        }
        self.seen += 1;
        self.over += u32::from(over_budget);
        self.over > ALLOWED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_slow_frames_a_second_are_tolerated() {
        let mut budget = Budget::default();
        for second in 0..10 {
            for frame in 0..WINDOW {
                let slow = frame < ALLOWED;
                assert!(!budget.record(slow), "second {second}, frame {frame}");
            }
        }
    }

    #[test]
    fn more_slow_frames_than_that_within_a_second_are_too_slow() {
        let mut budget = Budget::default();
        for _ in 0..50 {
            assert!(!budget.record(false));
        }
        for _ in 0..ALLOWED {
            assert!(!budget.record(true));
        }
        assert!(budget.record(true), "one more is too many");
    }
}
