//! When a sentence ends, as it reads after its words: "Painting the boat until 17:00".

use time::{OffsetDateTime, PrimitiveDateTime, Time};

use super::{end_of_today, short_month};
use crate::local_time;

/// An end this near is a time alone even when it's after midnight.
const SOON: time::Duration = time::Duration::hours(12);

/// What follows a sentence that goes at `clear_at`, on this computer's clock: "until
/// 17:00", "until midnight", or with the date when it's further off. Nothing when
/// `text` ends by saying so itself, as people wrote it before the end showed.
pub fn until_words(text: &str, clear_at: OffsetDateTime, now: OffsetDateTime) -> Option<String> {
    let (at, now) = (
        local_time::wall_clock(clear_at),
        local_time::wall_clock(now),
    );
    (!says_its_end(text)).then(|| format!("until {}", moment(at, now)))
}

/// `at` in as few words as tell it apart from other times, seen from `now`.
fn moment(at: PrimitiveDateTime, now: PrimitiveDateTime) -> String {
    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
    let day = format!("{} {}", at.day(), short_month(at.month()));
    match at.time() == Time::MIDNIGHT {
        true if at == end_of_today(now) => "midnight".to_owned(),
        _ if at.date() == now.date() || at - now < SOON => clock,
        _ => format!("{day}, {clock}"),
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
        assert_eq!(read(datetime!(2026-12-25 0:00)), "25 Dec, 00:00");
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
        let words = until_words("Lunch", at, now).expect("said");
        assert!(words.starts_with("until "), "{words}");
        assert_eq!(until_words("Lunch until 3", at, now), None);
    }
}
