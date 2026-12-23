//! An end written in the status itself: "Painting the boat until 17:00", "Lunch for 30
//! min". Only at the very end, and only what can hardly be anything else: in doubt the
//! words are someone's own and stay as they are.
//!
//! - "until", "till" or "til", then a time: `17:00`, `17.00`, `17`, `5`, `5 pm`, `5:30pm`,
//!   `noon`, `midnight`, `24:00`.
//! - "for", then a length of up to a day: `30 min`, `2h`, `1 hour`, `an hour`, `half an hour`.
//!
//! A time that has passed today is tomorrow's. An hour from 1 to 12 that doesn't say which
//! half of the day it means is whichever comes first: "until 5" at 14:32 is 17:00. "05:00"
//! and "0:30" say it. Midnight is the next one. All of it is on this computer's clock.

use time::{Duration, OffsetDateTime, PrimitiveDateTime, Time};

use crate::local_time;

/// The longest "for …" that is taken as an end.
const LONGEST: Duration = Duration::hours(24);
/// Before "for 3 hours", these tell how long something has lasted, not when it ends.
const HAS_LASTED: [&str; 6] = ["been", "already", "awake", "up", "since", "had"];

/// What a status says once its end is taken out of its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub text: String,
    pub goes: Goes,
}

/// When it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goes {
    /// At this time on the wall clock.
    At(PrimitiveDateTime),
    /// This long after it's set.
    After(Duration),
}

impl Goes {
    /// The moment a status set at `now` goes; `None` for a time the clocks skip.
    pub fn moment(self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        match self {
            Goes::At(at) => local_time::instant(at).filter(|at| *at > now),
            Goes::After(length) => Some(now + length),
        }
    }
}

/// The end `typed` says at `now` on the wall clock, and the words without it; `None` when
/// it says none, or would say nothing else.
pub fn read(typed: &str, now: PrimitiveDateTime) -> Option<Reading> {
    let (at, join) = placed(typed).filter(|(_, word)| joins(word)).last()?;
    let said = typed[at + join.len()..].trim().to_lowercase();
    let before = typed[..at].trim();
    let goes = match join.eq_ignore_ascii_case("for") {
        true if lasted(before) => return None,
        true => Goes::After(length(&said)?),
        // "9 till 5" is a range: without its end it would say something else.
        false if ends_in_a_time(before) => return None,
        false => Goes::At(clock(&said)?.next(now)?),
    };
    let text = before.trim_end_matches([',', ';', ':', '-', '–', '—', '·', ' ']);
    (!text.is_empty()).then(|| Reading {
        text: text.to_owned(),
        goes,
    })
}

/// Each word of `text` with where it starts.
fn placed(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut from = 0;
    text.split_whitespace().filter_map(move |word| {
        let at = from + text[from..].find(word)?;
        from = at + word.len();
        Some((at, word))
    })
}

fn joins(word: &str) -> bool {
    ["until", "till", "til", "for"]
        .iter()
        .any(|join| word.eq_ignore_ascii_case(join))
}

/// Whether the last word or two of `before` are a time ("9", "5 pm").
fn ends_in_a_time(before: &str) -> bool {
    let words: Vec<_> = before.split_whitespace().collect();
    (1..=words.len().min(2)).any(|n| {
        let last = words[words.len() - n..].join(" ").to_lowercase();
        clock(&last).is_some()
    })
}

/// Whether `before` tells of something that has gone on until now ("Been up").
fn lasted(before: &str) -> bool {
    before.split_whitespace().any(|word| {
        let word = word.to_lowercase().replace('’', "'");
        HAS_LASTED.contains(&word.as_str()) || word.ends_with("'ve")
    })
}

/// A time of day as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clock {
    Exact(Time),
    /// This one or the one twelve hours on (it holds the earlier).
    EitherHalf(Time),
}

impl Clock {
    /// The first moment after `now` that a clock shows it.
    fn next(self, now: PrimitiveDateTime) -> Option<PrimitiveDateTime> {
        let next = |time: Time| {
            let today = now.date().with_time(time);
            match today > now {
                true => Some(today),
                false => Some(now.date().next_day()?.with_time(time)),
            }
        };
        match self {
            Clock::Exact(time) => next(time),
            Clock::EitherHalf(time) => Some(next(time)?.min(next(time + Duration::hours(12))?)),
        }
    }
}

/// `said` (in small letters) as a time of day.
fn clock(said: &str) -> Option<Clock> {
    let said = said.replace("a.m.", "am").replace("p.m.", "pm");
    let said = said.trim_end_matches(['.', '!']);
    match said {
        "midnight" => return Some(Clock::Exact(Time::MIDNIGHT)),
        "noon" | "midday" => return Time::from_hms(12, 0, 0).ok().map(Clock::Exact),
        _ => {}
    }
    let (digits, half) = match (said.strip_suffix("am"), said.strip_suffix("pm")) {
        (Some(digits), _) => (digits.trim_end(), Some(0)),
        (_, Some(digits)) => (digits.trim_end(), Some(12)),
        _ => (said, None),
    };
    let (hour, minute) = match digits.split_once([':', '.']) {
        Some((hour, minute)) if minute.len() == 2 => (hour, number(minute)?),
        Some(_) => return None,
        None => (digits, 0),
    };
    let zero_first = hour.starts_with('0');
    if hour.len() > 2 {
        return None;
    }
    let hour = number(hour)?;
    let time = |hour| Time::from_hms(hour, minute, 0).ok();
    match (hour, half) {
        (1..=12, Some(half)) => time(hour % 12 + half).map(Clock::Exact),
        (_, Some(_)) => None,
        (24, None) if minute == 0 => Some(Clock::Exact(Time::MIDNIGHT)),
        (1..=12, None) if !zero_first => time(hour % 12).map(Clock::EitherHalf),
        (_, None) => time(hour).map(Clock::Exact),
    }
}

/// `said` (in small letters) as a length of time, up to a day.
fn length(said: &str) -> Option<Duration> {
    let said = said.trim_end_matches(['.', '!']);
    let length = match said {
        "an hour" => Duration::hours(1),
        "half an hour" => Duration::minutes(30),
        _ => {
            let unit = said.find(|c: char| !c.is_ascii_digit())?;
            let (many, unit) = said.split_at(unit);
            let many = many.parse::<u16>().ok()?;
            match unit.trim_start() {
                "min" | "mins" | "minute" | "minutes" => Duration::minutes(many.into()),
                "h" | "hr" | "hrs" | "hour" | "hours" => Duration::hours(many.into()),
                // Not "m": that may be metres.
                _ => return None,
            }
        }
    };
    (length > Duration::ZERO && length <= LONGEST).then_some(length)
}

/// A number written in digits alone.
fn number(digits: &str) -> Option<u8> {
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    plain.then(|| digits.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: PrimitiveDateTime = datetime!(2026-12-23 14:32:10);

    #[track_caller]
    fn ends(typed: &str, text: &str, at: PrimitiveDateTime) {
        let reading = read(typed, NOW).unwrap_or_else(|| panic!("{typed:?} says its end"));
        assert_eq!(reading.text, text);
        assert_eq!(reading.goes, Goes::At(at), "{typed:?}");
    }

    #[test]
    fn a_time_at_the_end_is_when_it_goes() {
        let five = datetime!(2026-12-23 17:00);
        ends("Painting the boat until 17:00", "Painting the boat", five);
        ends("Painting the boat til 17", "Painting the boat", five);
        ends("Painting the boat Till 17.00", "Painting the boat", five);
        ends(
            "🎨 Painting  the boat, until 17:00.",
            "🎨 Painting  the boat",
            five,
        );
        ends("🍜 until 17:00", "🍜", five);
        ends("Here until 4, away until 17:00", "Here until 4, away", five);
    }

    #[test]
    fn twelve_hour_writing_is_read_too() {
        ends("Out until 5 pm", "Out", datetime!(2026-12-23 17:00));
        ends("Out until 5:30PM", "Out", datetime!(2026-12-23 17:30));
        ends("Out until 9 a.m.", "Out", datetime!(2026-12-24 9:00));
        ends("Out until 12am", "Out", datetime!(2026-12-24 0:00));
        ends("Out until 12 pm", "Out", datetime!(2026-12-24 12:00));
        ends("Out until noon", "Out", datetime!(2026-12-24 12:00));
    }

    #[test]
    fn an_hour_that_could_be_either_is_the_next_one() {
        ends("Out until 5", "Out", datetime!(2026-12-23 17:00));
        ends("Out until 5:30", "Out", datetime!(2026-12-23 17:30));
        ends("Out until 2", "Out", datetime!(2026-12-24 2:00));
        ends("Out until 12", "Out", datetime!(2026-12-24 0:00));
        ends("Out until 05:00", "Out", datetime!(2026-12-24 5:00));
        let morning = read("Out until 12", datetime!(2026-12-23 9:00)).expect("an end");
        assert_eq!(morning.goes, Goes::At(datetime!(2026-12-23 12:00)));
    }

    #[test]
    fn a_time_already_past_today_is_tomorrows() {
        ends("Out until 14:00", "Out", datetime!(2026-12-24 14:00));
        ends("Out until 14:32", "Out", datetime!(2026-12-24 14:32));
        ends("Out until 14:33", "Out", datetime!(2026-12-23 14:33));
    }

    #[test]
    fn midnight_is_the_next_one_however_its_written() {
        for midnight in ["midnight", "24:00", "00:00", "0:00", "24", "0"] {
            let typed = format!("Out until {midnight}");
            ends(&typed, "Out", datetime!(2026-12-24 0:00));
        }
        ends("Out until 0:30", "Out", datetime!(2026-12-24 0:30));
    }

    #[test]
    fn a_length_counts_from_when_its_set() {
        for (typed, minutes) in [
            ("Lunch for 30 min", 30),
            ("Lunch for 30min", 30),
            ("Lunch for 45 minutes", 45),
            ("Lunch for 2h", 120),
            ("Lunch for 1 hour", 60),
            ("Lunch for an hour", 60),
            ("Lunch for half an hour", 30),
            ("Lunch for 24 hours", 1440),
        ] {
            let reading = read(typed, NOW).unwrap_or_else(|| panic!("{typed:?} says its end"));
            assert_eq!(reading.text, "Lunch");
            assert_eq!(reading.goes, Goes::After(Duration::minutes(minutes)));
        }
    }

    #[test]
    fn words_that_could_mean_something_else_stay() {
        for typed in [
            "",
            "Painting the boat",
            "Waiting until 5 people are here",
            "Waiting until everyone is here",
            "Waiting for 5 people",
            "Waiting for 2",
            "until 17:00",
            "for 30 min",
            "Not until 25",
            "Not until 17:60",
            "Not until 17:5",
            "Not until 24:30",
            "Not until 13 pm",
            "Not until 0 am",
            "Not until 2027",
            "Not until 100",
            "Not until £5",
            "Not until +5",
            "Not until tomorrow",
            "Not until",
            "Working 9 till 5",
            "Open 09:00 until 17:00",
            "Open 9 am until 5 pm",
            "Running for 10 m",
            "Away for 3 days",
            "Away for 25 hours",
            "Away for 0 min",
            "Been coding for 6 hours",
            "Awake for 20 hours",
            "I’ve sat here for 2 hours",
            "Untilted 5",
            "Lunch (until 14)",
        ] {
            assert_eq!(read(typed, NOW), None, "{typed:?}");
        }
    }

    #[test]
    fn an_end_is_a_moment_ahead_on_this_computers_clock() {
        let now = OffsetDateTime::now_utc();
        let wall = local_time::wall_clock(now);
        let Reading { goes, .. } = read("Out until noon", wall).expect("an end");
        let at = goes.moment(now).expect("a moment");
        assert!(at > now && at - now <= Duration::hours(25));
        let there = local_time::wall_clock(at);
        assert_eq!((there.hour(), there.minute()), (12, 0));
        let half = Goes::After(Duration::minutes(30)).moment(now);
        assert_eq!(half, Some(now + Duration::minutes(30)));
    }
}
