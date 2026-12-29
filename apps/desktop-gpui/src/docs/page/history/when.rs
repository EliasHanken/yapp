//! Days and times as the history says them.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use time::OffsetDateTime;

/// A moment, where whoever looks is.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct When {
    at: Zoned,
    now: Zoned,
}

impl When {
    pub(super) fn new(at: OffsetDateTime, now: OffsetDateTime, tz: &TimeZone) -> When {
        let here = |at: OffsetDateTime| {
            let at = Timestamp::from_second(at.unix_timestamp()).unwrap_or_default();
            at.to_zoned(tz.clone())
        };
        When {
            at: here(at),
            now: here(now),
        }
    }

    pub(super) fn date(&self) -> Date {
        self.at.date()
    }

    /// "Today", "Yesterday", "Friday, 18 December", and its year if that's another.
    pub(super) fn day(&self) -> String {
        let (day, now) = (self.at.date(), self.now.date());
        match (now - day).get_days() {
            // A clock that's a little behind the server's.
            _ if day >= now => "Today".to_owned(),
            1 => "Yesterday".to_owned(),
            _ if day.year() == now.year() => day.strftime("%A, %-d %B").to_string(),
            _ => day.strftime("%A, %-d %B %Y").to_string(),
        }
    }

    /// "19:05".
    pub(super) fn time(&self) -> String {
        self.at.strftime("%H:%M").to_string()
    }

    /// "Yesterday, 19:05".
    pub(super) fn whole(&self) -> String {
        format!("{}, {}", self.day(), self.time())
    }

    /// The same in the middle of a sentence, and only the time if it's on the same day as
    /// `other`.
    pub(super) fn beside(&self, other: &When) -> String {
        if self.date() == other.date() {
            return self.time();
        }
        let day = match self.day() {
            day if day == "Today" || day == "Yesterday" => day.to_lowercase(),
            day => day,
        };
        format!("{day}, {}", self.time())
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    fn when(at: OffsetDateTime) -> When {
        let two_east = TimeZone::fixed(jiff::tz::offset(2));
        When::new(at, datetime!(2026-12-29 14:00 UTC), &two_east)
    }

    #[test]
    fn a_day_is_the_day_where_you_are() {
        // Half past midnight there, and the day before in UTC.
        assert_eq!(
            when(datetime!(2026-12-28 22:30 UTC)).whole(),
            "Today, 00:30"
        );
        assert_eq!(
            when(datetime!(2026-12-28 21:30 UTC)).whole(),
            "Yesterday, 23:30"
        );
        assert_eq!(
            when(datetime!(2026-12-18 20:15 UTC)).day(),
            "Friday, 18 December"
        );
        assert_eq!(
            when(datetime!(2025-12-31 20:15 UTC)).day(),
            "Wednesday, 31 December 2025"
        );
        assert_eq!(
            when(datetime!(2026-12-30 08:00 UTC)).day(),
            "Today",
            "a clock behind"
        );
    }

    #[test]
    fn a_day_is_named_only_where_its_another() {
        let evening = when(datetime!(2026-12-28 17:05 UTC));
        let before = when(datetime!(2026-12-28 16:20 UTC));
        assert_eq!(before.beside(&evening), "18:20");
        let today = when(datetime!(2026-12-29 10:00 UTC));
        assert_eq!(evening.beside(&today), "yesterday, 19:05");
        let older = when(datetime!(2026-12-18 20:15 UTC));
        assert_eq!(older.beside(&today), "Friday, 18 December, 22:15");
    }
}
