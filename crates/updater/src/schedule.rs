//! When to check for updates: every few hours, and after a failed check (offline, the
//! host blocked or down) sooner, backing off. A failed check never blocks anything; it
//! only moves the next one (T57). The caller owns the timer.

use std::time::Duration;

/// The waits between checks.
#[derive(Debug, Clone, Default)]
pub struct Schedule {
    failures: u32,
}

impl Schedule {
    /// Between checks that work.
    pub const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
    /// After the first failure; doubled after each one that follows, up to [`Self::EVERY`].
    pub const FIRST_RETRY: Duration = Duration::from_secs(10 * 60);

    /// The wait after a check that worked.
    pub fn after_success(&mut self) -> Duration {
        self.failures = 0;
        Self::EVERY
    }

    /// The wait after a check that failed.
    pub fn after_failure(&mut self) -> Duration {
        let doubled = 1u32.checked_shl(self.failures).unwrap_or(u32::MAX);
        self.failures = self.failures.saturating_add(1);
        Self::FIRST_RETRY
            .checked_mul(doubled)
            .map_or(Self::EVERY, |d| d.min(Self::EVERY))
    }
}
