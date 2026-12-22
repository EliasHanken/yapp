//! Times people and bots send us. Each is stored in UTC, and the calendar ends: a time
//! with an offset near either end has no place on it in UTC.

use time::{OffsetDateTime, UtcOffset};

/// `at` told in UTC, if the calendar has it there. Check a time from outside with this
/// before storing or comparing it in the database.
pub fn in_utc(at: OffsetDateTime) -> Option<OffsetDateTime> {
    at.checked_to_offset(UtcOffset::UTC)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn a_time_is_told_in_utc_or_not_at_all() {
        let noon = datetime!(2026-12-22 12:00 +1);
        assert_eq!(in_utc(noon), Some(datetime!(2026-12-22 11:00 UTC)));
        assert_eq!(in_utc(noon).map(|t| t.offset()), Some(UtcOffset::UTC));
        let last = datetime!(9999-12-31 23:59 UTC);
        assert_eq!(in_utc(last), Some(last));
        assert_eq!(in_utc(datetime!(9999-12-31 23:59 -1)), None);
        assert_eq!(in_utc(datetime!(-9999-01-01 00:01 +1)), None);
    }
}
