//! How long a microphone or speakers may do nothing before they're given up. Counted where
//! it's looked at, not on the thread that uses them: opening them may never come back.

use std::time::{Duration, Instant};

/// The most that one look counts for: after a longer time without one the computer slept
/// or the app was paused, and the device had no chance either.
const LONGEST_LOOK: Duration = Duration::from_millis(500);

pub(super) struct Patience {
    moved: u64,
    looked: Instant,
    waited: Duration,
}

impl Patience {
    pub(super) fn new(now: Instant) -> Patience {
        Patience {
            moved: 0,
            looked: now,
            waited: Duration::ZERO,
        }
    }

    /// Wait as long again.
    pub(super) fn restart(&mut self) {
        self.waited = Duration::ZERO;
    }

    /// Whether it did nothing for `limit`. `moved` is any count that changes as it does
    /// something.
    pub(super) fn is_over(&mut self, moved: u64, limit: Duration, now: Instant) -> bool {
        let since = now.saturating_duration_since(self.looked);
        self.looked = now;
        if moved == self.moved {
            self.waited += since.min(LONGEST_LOOK);
        } else {
            (self.moved, self.waited) = (moved, Duration::ZERO);
        }
        self.waited >= limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;
    const LIMIT: Duration = Duration::from_secs(3);

    #[test]
    fn it_is_over_once_nothing_moved_for_that_long() {
        let start = Instant::now();
        let mut patience = Patience::new(start);
        let over = |at: u64, moved, patience: &mut Patience| {
            (patience).is_over(moved, LIMIT, start + MS(at * 100))
        };
        assert!((1..30).all(|at| !over(at, 0, &mut patience)));
        assert!(over(30, 0, &mut patience));
        // Each time something moves, there's as long again.
        let mut patience = Patience::new(start);
        assert!((1..200).all(|at| !over(at, at / 25, &mut patience)));
    }

    #[test]
    fn a_computer_that_slept_is_no_reason_to_give_up() {
        let start = Instant::now();
        let mut patience = Patience::new(start);
        assert!(!patience.is_over(1, LIMIT, start + MS(100)));
        let woke = start + Duration::from_secs(3_600);
        // It gets time to come back too.
        assert!((0..25).all(|n| !patience.is_over(1, LIMIT, woke + MS(n * 100))));
        assert!((25..32).any(|n| patience.is_over(1, LIMIT, woke + MS(n * 100))));
    }
}
