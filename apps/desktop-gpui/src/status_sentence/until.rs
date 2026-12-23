//! When a sentence ends, as it reads after its words: "Painting the boat until 17:00".

use time::{Date, OffsetDateTime, PrimitiveDateTime, Time};

use super::end_of_today;
use crate::local_time;

/// An end this near is a time alone even when it's after midnight.
const SOON: time::Duration = time::Duration::hours(12);

/// What follows a sentence that goes at `clear_at`: " until 17:00", " until midnight", or
/// with the date when it's further off. Nothing when `text` ends by saying so itself, as
/// people wrote it before the end showed.
///
/// It's this computer's clock. Beside the clock of someone `elsewhere` it says so ("until
/// 11:00 your time"), and an end they wrote themselves is theirs, so yours follows it.
pub fn until_words(
    text: &str,
    clear_at: OffsetDateTime,
    elsewhere: bool,
    now: OffsetDateTime,
) -> Option<String> {
    let end = end(clear_at, now);
    match (says_its_end(text), elsewhere) {
        (false, false) => Some(format!(" until {end}")),
        (false, true) => Some(format!(" until {end} your time")),
        (true, true) => Some(format!(", {end} your time")),
        (true, false) => None,
    }
}

/// `clear_at` on this computer's clock: "17:00", "midnight", "midnight tomorrow", "24 Dec,
/// 09:00" or "the end of 26 Dec".
pub(super) fn end(clear_at: OffsetDateTime, now: OffsetDateTime) -> String {
    moment(
        local_time::wall_clock(clear_at),
        local_time::wall_clock(now),
    )
}

/// When a sentence goes, or went, for whoever sets it: "at 17:00", "tomorrow at 09:00", "at
/// midnight", "on 26 Dec at 09:00".
pub(super) fn when(clear_at: OffsetDateTime, now: OffsetDateTime) -> String {
    day_and_time(
        local_time::wall_clock(clear_at),
        local_time::wall_clock(now),
    )
}

fn day_and_time(at: PrimitiveDateTime, now: PrimitiveDateTime) -> String {
    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
    let day = at.date();
    if day == now.date() || (at.time() == Time::MIDNIGHT && at > now) {
        format!("at {}", moment(at, now))
    } else if Some(day) == now.date().next_day() {
        format!("tomorrow at {clock}")
    } else {
        format!("on {} {} at {clock}", day.day(), short_month(day.month()))
    }
}

/// `at` in as few words as tell it apart from other times, seen from `now`. A midnight
/// goes by the day it ends, as people say it: "25 Dec, 00:00" reads as the evening after.
fn moment(at: PrimitiveDateTime, now: PrimitiveDateTime) -> String {
    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
    let day = |date: Date| format!("{} {}", date.day(), short_month(date.month()));
    let tonight = end_of_today(now);
    match at.date().previous_day() {
        Some(ends) if at.time() == Time::MIDNIGHT && at > now => match at {
            _ if at == tonight => "midnight".to_owned(),
            _ if at == end_of_today(tonight) => "midnight tomorrow".to_owned(),
            _ => format!("the end of {}", day(ends)),
        },
        _ if at.date() == now.date() || at - now < SOON => clock,
        _ => format!("{}, {clock}", day(at.date())),
    }
}

/// A month's first three letters ("Dec").
fn short_month(month: time::Month) -> &'static str {
    use time::Month::*;
    match month {
        January => "Jan",
        February => "Feb",
        March => "Mar",
        April => "Apr",
        May => "May",
        June => "Jun",
        July => "Jul",
        August => "Aug",
        September => "Sep",
        October => "Oct",
        November => "Nov",
        December => "Dec",
    }
}

/// Whether `text` ends with "until" and a word or two ("back until 5 pm").
fn says_its_end(text: &str) -> bool {
    let mut last = text.split_whitespace().rev().take(3);
    last.next().is_some()
        && last.any(|word| {
            ["until", "till", "til"]
                .iter()
                .any(|until| word.eq_ignore_ascii_case(until))
        })
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn an_end_reads_as_a_time_midnight_or_a_date() {
        let now = datetime!(2026-12-23 14:32);
        let read = |at| moment(at, now);
        assert_eq!(read(datetime!(2026-12-23 17:00)), "17:00");
        assert_eq!(read(datetime!(2026-12-23 9:05)), "09:05");
        assert_eq!(read(datetime!(2026-12-24 0:00)), "midnight");
        assert_eq!(read(datetime!(2026-12-24 2:00)), "02:00", "tonight");
        assert_eq!(read(datetime!(2026-12-24 9:00)), "24 Dec, 09:00");
        assert_eq!(read(datetime!(2026-12-25 0:00)), "midnight tomorrow");
        assert_eq!(read(datetime!(2026-12-26 0:00)), "the end of 25 Dec");
        assert_eq!(read(datetime!(2027-01-01 0:00)), "the end of 31 Dec");
    }

    #[test]
    fn whoever_sets_it_hears_which_day_it_goes() {
        let now = datetime!(2026-12-23 14:32);
        let read = |at| day_and_time(at, now);
        assert_eq!(read(datetime!(2026-12-23 17:00)), "at 17:00");
        assert_eq!(read(datetime!(2026-12-24 0:00)), "at midnight");
        assert_eq!(read(datetime!(2026-12-24 2:00)), "tomorrow at 02:00");
        assert_eq!(read(datetime!(2026-12-24 14:00)), "tomorrow at 14:00");
        assert_eq!(read(datetime!(2026-12-25 0:00)), "at midnight tomorrow");
        assert_eq!(read(datetime!(2026-12-26 9:00)), "on 26 Dec at 09:00");
        assert_eq!(read(datetime!(2026-12-27 0:00)), "at the end of 26 Dec");
    }

    #[test]
    fn an_end_thats_behind_is_said_by_its_own_day() {
        let now = datetime!(2026-12-23 14:32);
        let read = |at| day_and_time(at, now);
        assert_eq!(read(datetime!(2026-12-23 14:30)), "at 14:30");
        assert_eq!(read(datetime!(2026-12-23 0:00)), "at 00:00");
        assert_eq!(read(datetime!(2026-12-22 17:00)), "on 22 Dec at 17:00");
        assert_eq!(read(datetime!(2026-12-22 0:00)), "on 22 Dec at 00:00");
    }

    #[test]
    fn a_sentence_that_says_its_end_isnt_told_twice() {
        for said in [
            "Focusing until 17:00",
            "Away till 5",
            "Lunch Til 5 pm",
            "On a train until tomorrow",
        ] {
            assert!(says_its_end(said), "{said}");
        }
        for open in [
            "Painting the boat",
            "",
            "until",
            "Waiting until everyone is here",
            "Untilted",
        ] {
            assert!(!says_its_end(open), "{open}");
        }
    }

    #[test]
    fn the_words_follow_the_sentence_only_where_theyre_missing() {
        let now = OffsetDateTime::now_utc();
        let at = now + time::Duration::hours(1);
        let words = until_words("Lunch", at, false, now).expect("said");
        assert!(words.starts_with(" until "), "{words}");
        assert_eq!(until_words("Lunch until 3", at, false, now), None);
    }

    #[test]
    fn beside_another_clock_the_end_says_its_yours() {
        let now = OffsetDateTime::now_utc();
        let at = now + time::Duration::hours(1);
        let end = end(at, now);
        let said = |text| until_words(text, at, true, now).expect("said");
        assert_eq!(said("Lunch"), format!(" until {end} your time"));
        assert_eq!(said("Lunch until 3"), format!(", {end} your time"));
    }
}
