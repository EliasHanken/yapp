//! When a page was changed, as the list says it: in few words, in a column. A screen reader gets
//! the longer words ([`super::who_and_when`]).

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use time::OffsetDateTime;

fn local(at: OffsetDateTime, tz: &TimeZone) -> Option<Zoned> {
    let at = Timestamp::from_second(at.unix_timestamp()).ok()?;
    Some(at.to_zoned(tz.clone()))
}

fn days_since(at: Date, now: Date) -> i32 {
    (now - at).get_days()
}

/// How long ago `at` was: "now", "40 min", "3 h", "yesterday", "2 days", "12 Dec". `short` is
/// for a narrow list: "40m", "3h", "1d".
pub(super) fn how_long_ago(
    at: OffsetDateTime,
    now: OffsetDateTime,
    tz: &TimeZone,
    short: bool,
) -> String {
    let minutes = (now - at).whole_minutes().max(0);
    let (Some(at), Some(now)) = (local(at, tz), local(now, tz)) else {
        return String::new();
    };
    // A clock that's a little behind the server's says it's tomorrow.
    let days = days_since(at.date(), now.date()).max(0);
    match (minutes, days, short) {
        (0, ..) => NOW.to_owned(),
        (m, _, true) if m < 60 => format!("{m}m"),
        (m, _, false) if m < 60 => format!("{m} min"),
        (m, 0, true) => format!("{}h", m / 60),
        (m, 0, false) => format!("{} h", m / 60),
        (_, 1, false) => "yesterday".to_owned(),
        (_, d @ 1..=6, true) => format!("{d}d"),
        (_, d @ 2..=6, false) => format!("{d} days"),
        _ if at.year() == now.year() => at.strftime("%-d %b").to_string(),
        (_, _, true) => at.strftime("%Y").to_string(),
        _ => at.strftime("%b %Y").to_string(),
    }
}

/// What [`how_long_ago`] says within the first minute.
pub(super) const NOW: &str = "now";

/// The part of the list by day that `at` belongs in: "Today", "Yesterday", "The last 7 days",
/// "Earlier in December", "November", "December 2025".
pub(super) fn day_group(at: OffsetDateTime, now: OffsetDateTime, tz: &TimeZone) -> String {
    let (Some(at), Some(now)) = (local(at, tz), local(now, tz)) else {
        return "Earlier".to_owned();
    };
    match days_since(at.date(), now.date()) {
        ..=0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        2..=6 => "The last 7 days".to_owned(),
        _ if at.year() != now.year() => at.strftime("%B %Y").to_string(),
        _ if at.month() == now.month() => at.strftime("Earlier in %B").to_string(),
        _ => at.strftime("%B").to_string(),
    }
}

/// When it was, under the name of its [`day_group`]: "14:02", "Sun", "14 Dec".
pub(super) fn when_in_group(at: OffsetDateTime, now: OffsetDateTime, tz: &TimeZone) -> String {
    let (Some(at), Some(now)) = (local(at, tz), local(now, tz)) else {
        return String::new();
    };
    let says = match days_since(at.date(), now.date()) {
        ..=1 => "%H:%M",
        2..=6 => "%a",
        _ => "%-d %b",
    };
    at.strftime(says).to_string()
}

#[cfg(test)]
mod tests {
    use time::Duration;
    use time::macros::datetime;

    use super::*;

    const NOON: OffsetDateTime = datetime!(2026-12-20 12:00 UTC);

    fn ago(back: Duration) -> [String; 2] {
        [false, true].map(|short| how_long_ago(NOON - back, NOON, &TimeZone::UTC, short))
    }

    #[test]
    fn a_change_is_said_in_a_word_or_two() {
        assert_eq!(ago(Duration::seconds(59)), ["now", "now"]);
        assert_eq!(
            ago(Duration::seconds(-90)),
            ["now", "now"],
            "a clock behind"
        );
        assert_eq!(ago(Duration::minutes(40)), ["40 min", "40m"]);
        assert_eq!(ago(Duration::hours(3)), ["3 h", "3h"]);
        // Not "13 h": the day is what people remember.
        assert_eq!(ago(Duration::hours(13)), ["yesterday", "1d"]);
        assert_eq!(ago(Duration::days(2)), ["2 days", "2d"]);
        assert_eq!(ago(Duration::days(8)), ["12 Dec", "12 Dec"]);
        assert_eq!(ago(Duration::days(400)), ["Nov 2025", "2025"]);
    }

    #[test]
    fn right_after_midnight_a_minute_ago_isnt_yesterday() {
        let now = datetime!(2026-12-20 0:05 UTC);
        let at = now - Duration::minutes(10);
        assert_eq!(how_long_ago(at, now, &TimeZone::UTC, false), "10 min");
        assert_eq!(day_group(at, now, &TimeZone::UTC), "Yesterday");
    }

    #[test]
    fn days_are_put_together_the_further_back_they_are() {
        let said = |back: i64| {
            let at = NOON - Duration::days(back);
            let of = |f: fn(OffsetDateTime, OffsetDateTime, &TimeZone) -> String| {
                f(at, NOON, &TimeZone::UTC)
            };
            (of(day_group), of(when_in_group))
        };
        let expected = [
            (-1, "Today", "12:00"),
            (0, "Today", "12:00"),
            (1, "Yesterday", "12:00"),
            (6, "The last 7 days", "Mon"),
            (7, "Earlier in December", "13 Dec"),
            (20, "November", "30 Nov"),
            (365, "December 2025", "20 Dec"),
        ];
        for (back, group, when) in expected {
            assert_eq!(said(back), (group.to_owned(), when.to_owned()), "{back}");
        }
    }

    #[test]
    fn its_your_own_day_that_counts() {
        let late = datetime!(2026-12-19 23:30 UTC);
        let oslo = TimeZone::fixed(jiff::tz::offset(1));
        assert_eq!(day_group(late, NOON, &oslo), "Today");
        assert_eq!(day_group(late, NOON, &TimeZone::UTC), "Yesterday");
    }
}
