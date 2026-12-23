//! An end written in the status itself: "Painting the boat until 17:00", "Lunch for 30
//! min". Only at the very end, and only what can hardly be anything else: in doubt the
//! words are someone's own and stay as they are.
//!
//! - "until", "till" or "til", then a time: `17:00`, `17.00`, `17`, `5`, `5 pm`, `5:30pm`,
//!   `noon`, `midnight`, `24:00`.
//! - "for", then a length of up to a day: `30 min`, `2h`, `1.5 hours`, `an hour`, `half an
//!   hour`.
//!
//! With a dot it's a time only if it can't be a date: `17.00` and `18.30`, but not `06.01`.
//! A time that has passed today is tomorrow's. An hour from 1 to 12 that doesn't say which
//! half of the day it means is whichever comes first: "until 5" at 14:32 is 17:00. "05:00"
//! and "0:30" say it. Midnight is the next one. All of it is on this computer's clock.

use jiff::tz::TimeZone;
use time::{Duration, OffsetDateTime, Time};

use crate::local_time;

/// The longest "for …" that is taken as an end.
const LONGEST: Duration = Duration::hours(24);
/// Before "for 3 hours", these tell how long something has lasted, not when it ends.
const HAS_LASTED: [&str; 5] = ["been", "already", "awake", "since", "had"];
/// "Up" does too at the start or after one of these, but not in "Tidying up".
const STILL_UP: [&str; 4] = ["still", "i'm", "am", "stayed"];

/// What a status says once its end is taken out of its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub text: String,
    pub said: Said,
}

/// An end as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    /// "until 17:00".
    Until(Clock),
    /// "for 30 min".
    For(Duration),
}

impl Said {
    /// The moment meant by whoever writes it at `now`.
    pub fn moment(self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        self.moment_in(now, &TimeZone::system())
    }

    fn moment_in(self, now: OffsetDateTime, tz: &TimeZone) -> Option<OffsetDateTime> {
        match self {
            Said::Until(clock) => clock.next(now, tz),
            Said::For(length) => Some(now + length),
        }
    }
}

/// The end `typed` says, and the words without it; `None` when it says none, or would say
/// nothing else.
pub fn read(typed: &str) -> Option<Reading> {
    let (at, join) = placed(typed).filter(|(_, word)| joins(word)).last()?;
    let end = typed[at + join.len()..].trim().to_lowercase();
    let before = typed[..at].trim();
    let said = match join.eq_ignore_ascii_case("for") {
        true if lasted(before) => return None,
        true => Said::For(length(&end)?),
        // "9 till 5" is a range: without its end it would say something else.
        false if ends_in_a_time(before) => return None,
        false => Said::Until(clock(&end)?),
    };
    let text = before.trim_end_matches([',', ';', ':', '-', '–', '—', '·', ' ']);
    (!text.is_empty()).then(|| Reading {
        text: text.to_owned(),
        said,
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

/// Whether the last word or two of `before` are a time ("9", "5 pm"), or could be ("06.01").
fn ends_in_a_time(before: &str) -> bool {
    let words: Vec<_> = before.split_whitespace().collect();
    (1..=words.len().min(2)).any(|n| {
        let last = words[words.len() - n..].join(" ").to_lowercase();
        time_of_day(&last).is_some()
    })
}

/// Whether `before` tells of something that has gone on until now ("Been up").
fn lasted(before: &str) -> bool {
    let words: Vec<_> = before
        .split_whitespace()
        .map(|word| word.to_lowercase().replace('’', "'"))
        // An emoji before the words isn't one.
        .filter(|word| word.contains(char::is_alphanumeric))
        .collect();
    let has_lasted = |word: &String| HAS_LASTED.contains(&word.as_str()) || word.ends_with("'ve");
    words.iter().any(has_lasted)
        || words
            .iter()
            .enumerate()
            .any(|(n, word)| word == "up" && (n == 0 || STILL_UP.contains(&words[n - 1].as_str())))
}

/// A time of day as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    Exact(Time),
    /// This one or the one twelve hours on (it holds the earlier).
    EitherHalf(Time),
}

impl Clock {
    /// The first moment after `now` that a clock in `tz` shows it.
    fn next(self, now: OffsetDateTime, tz: &TimeZone) -> Option<OffsetDateTime> {
        let next = |time| local_time::next_time_in(time, now, tz);
        match self {
            Clock::Exact(time) => next(time),
            Clock::EitherHalf(time) => {
                let halves = [next(time), next(time + Duration::hours(12))];
                halves.into_iter().flatten().min()
            }
        }
    }
}

/// `said` (in small letters) as a time of day, unless it could be a date as well.
fn clock(said: &str) -> Option<Clock> {
    time_of_day(said).filter(|_| !could_be_a_date(said))
}

/// Whether `said` is two numbers with a dot between them that are a day and a month, in
/// either order: "06.01", "24.12", "9.30". No time on the hour, the half or a quarter from
/// 13 on is one.
fn could_be_a_date(said: &str) -> bool {
    let numbers = said.trim_end_matches(['.', '!']).split_once('.');
    let Some((a, b)) = numbers.and_then(|(a, b)| number(a).zip(number(b))) else {
        return false;
    };
    let date = |day, month| (1..=31).contains(&day) && (1..=12).contains(&month);
    date(a, b) || date(b, a)
}

/// `said` (in small letters) as a time of day.
fn time_of_day(said: &str) -> Option<Clock> {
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
            let unit = said.find(|c: char| !c.is_ascii_digit() && !['.', ','].contains(&c))?;
            let (many, unit) = said.split_at(unit);
            let unit = match unit.trim_start() {
                "min" | "mins" | "minute" | "minutes" => Duration::MINUTE,
                "h" | "hr" | "hrs" | "hour" | "hours" => Duration::HOUR,
                // Not "m": that may be metres.
                _ => return None,
            };
            unit * i32::try_from(hundredths(many)?).ok()? / 100
        }
    };
    (length > Duration::ZERO && length <= LONGEST).then_some(length)
}

/// "30" and "1.5" as hundredths. "1.30" is neither one and a third nor surely an hour and a
/// half, so of two decimals only the quarters are read.
fn hundredths(many: &str) -> Option<u32> {
    let (whole, part) = many.split_once(['.', ',']).unwrap_or((many, "0"));
    let part = match (part, part.len()) {
        ("25" | "50" | "75", _) => number(part)?,
        (_, 1) => number(part)? * 10,
        _ => return None,
    };
    let plain = !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit());
    let whole = plain.then(|| whole.parse::<u32>().ok()).flatten()?;
    whole.checked_mul(100)?.checked_add(part.into())
}

/// A number written in digits alone.
fn number(digits: &str) -> Option<u8> {
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    plain.then(|| digits.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use time::PrimitiveDateTime;
    use time::macros::datetime;

    use super::*;

    const NOW: PrimitiveDateTime = datetime!(2026-12-23 14:32:10);

    /// When what `typed` says is, for someone in UTC writing it at `now`.
    #[track_caller]
    fn at(typed: &str, now: PrimitiveDateTime) -> PrimitiveDateTime {
        let reading = read(typed).unwrap_or_else(|| panic!("{typed:?} says its end"));
        let at = reading.said.moment_in(now.assume_utc(), &TimeZone::UTC);
        let at = at.expect("a moment");
        PrimitiveDateTime::new(at.date(), at.time())
    }

    #[track_caller]
    fn ends(typed: &str, text: &str, when: PrimitiveDateTime) {
        assert_eq!(at(typed, NOW), when, "{typed:?}");
        assert_eq!(read(typed).expect("an end").text, text);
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
        let noon = datetime!(2026-12-23 12:00);
        assert_eq!(at("Out until 12", datetime!(2026-12-23 9:00)), noon);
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
    fn a_length_counts_from_when_its_written() {
        for (typed, minutes) in [
            ("Lunch for 30 min", 30),
            ("Lunch for 30min", 30),
            ("Lunch for 45 minutes", 45),
            ("Lunch for 2h", 120),
            ("Lunch for 1 hour", 60),
            ("Lunch for an hour", 60),
            ("Lunch for half an hour", 30),
            ("Lunch for 24 hours", 1440),
            ("Lunch for 1.5 hours", 90),
            ("Lunch for 0,5 h", 30),
            ("Lunch for 1.25 hours", 75),
        ] {
            let reading = read(typed).unwrap_or_else(|| panic!("{typed:?} says its end"));
            assert_eq!(reading.text, "Lunch");
            assert_eq!(reading.said, Said::For(Duration::minutes(minutes)));
        }
        let tidying = read("Tidying up for 30 min").expect("up isn't how long");
        assert_eq!(tidying.text, "Tidying up");
    }

    #[test]
    fn a_dotted_number_that_could_be_a_date_stays_words() {
        for date in ["06.01", "10.01", "6.1", "24.12", "12.24", "18.10", "9.30"] {
            let typed = format!("Away until {date}");
            assert_eq!(read(&typed), None, "{typed:?}");
        }
        for (time, hour, minute) in [("18.30", 18, 30), ("16.15", 16, 15), ("17.00", 17, 0)] {
            let when = NOW.date().with_hms(hour, minute, 0);
            ends(&format!("Out until {time}"), "Out", when.expect("a time"));
        }
        ends("Out until 22.45.", "Out", datetime!(2026-12-23 22:45));
        ends("Out until 06:01", "Out", datetime!(2026-12-24 6:01));
        ends("Out until 9.30 pm", "Out", datetime!(2026-12-23 21:30));
        assert_eq!(read("Open 10.01 until 17:00"), None, "still a range");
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
            "🥱 Up for 20 hours",
            "Still up for 2 hours",
            "Lunch for 1.30 hours",
            "Lunch for 1.5.5 hours",
            "Lunch for . hours",
            "I’ve sat here for 2 hours",
            "Untilted 5",
            "Lunch (until 14)",
        ] {
            assert_eq!(read(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn an_end_is_a_moment_ahead_on_this_computers_clock() {
        let now = OffsetDateTime::now_utc();
        let Reading { said, .. } = read("Out until noon").expect("an end");
        let at = said.moment(now).expect("a moment");
        assert!(at > now && at - now <= Duration::hours(25));
        let there = local_time::wall_clock(at);
        assert_eq!((there.hour(), there.minute()), (12, 0));
        let half = Said::For(Duration::minutes(30)).moment(now);
        assert_eq!(half, Some(now + Duration::minutes(30)));
    }
}
