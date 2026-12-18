//! Sending later (#165): when a scheduled message may be set to go out, and how many
//! one person may have waiting.

use std::time::Duration;

/// The furthest ahead a message can be scheduled: a year.
pub const MAX_SCHEDULE_AHEAD: Duration = Duration::from_secs(366 * 24 * 60 * 60);

/// How many messages one person may have waiting at once.
pub const MAX_SCHEDULED_PER_AUTHOR: usize = 100;

/// How many reminders one person may have at once, waiting or due (beta slice 9).
pub const MAX_REMINDERS: usize = 200;

/// Why a time can't be when a message goes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SendAtError {
    #[error("that time has passed")]
    Past,
    #[error("a message can be scheduled at most a year ahead")]
    TooFar,
}

/// Whether a message may be set to go out `ahead_ms` milliseconds from now (zero or
/// less: it has passed).
pub fn check_send_at(ahead_ms: i64) -> Result<(), SendAtError> {
    if ahead_ms <= 0 {
        Err(SendAtError::Past)
    } else if u128::from(ahead_ms.unsigned_abs()) > MAX_SCHEDULE_AHEAD.as_millis() {
        Err(SendAtError::TooFar)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_time_is_ahead_and_within_a_year() {
        let day = 24 * 3600 * 1000;
        assert_eq!(check_send_at(0), Err(SendAtError::Past));
        assert_eq!(check_send_at(-5), Err(SendAtError::Past));
        assert_eq!(check_send_at(1), Ok(()));
        assert_eq!(check_send_at(365 * day), Ok(()));
        assert_eq!(check_send_at(400 * day), Err(SendAtError::TooFar));
    }
}
