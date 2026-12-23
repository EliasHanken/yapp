//! When something should happen, in the person's own wall-clock time: a message sent
//! later (#165), or a command's time option (M3 slice 11). The quick
//! choices ("Later today 17:00", "Tomorrow 09:00", "Monday 09:00"), what they can type
//! for "Pick a time…", and how a time is said back to them. All of it is plain local
//! date and time: the app turns it into an instant with its time zone.

use time::{Date, Duration, PrimitiveDateTime, Time, Weekday};

/// The hour a "later" choice lands on in the morning, and late in the day.
const MORNING: Time = on_the_hour(9);
const AFTERNOON: Time = on_the_hour(17);
/// "Tonight" without an hour.
const EVENING: Time = on_the_hour(20);

const fn on_the_hour(hour: u8) -> Time {
    match Time::from_hms(hour, 0, 0) {
        Ok(time) => time,
        Err(_) => Time::MIDNIGHT,
    }
}

/// "Later today" is offered until this long before it.
const LATER_TODAY_LEAD: Duration = Duration::minutes(30);

/// A quick choice of when to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaterChoice {
    /// "Later today", "Tomorrow", "Monday".
    pub label: &'static str,
    /// The time beside it: "17:00", "Thu 09:00".
    pub when: String,
    pub at: PrimitiveDateTime,
}

/// The quick choices at `now`: later today (while there's time before 17:00), tomorrow
/// morning, and Monday morning (unless that's tomorrow).
pub fn later_choices(now: PrimitiveDateTime) -> Vec<LaterChoice> {
    let mut choices = Vec::new();
    let today = now.date();
    if now.time() < AFTERNOON && now + LATER_TODAY_LEAD <= today.with_time(AFTERNOON) {
        choices.push(LaterChoice {
            label: "Later today",
            when: clock(AFTERNOON),
            at: today.with_time(AFTERNOON),
        });
    }
    let tomorrow = today.next_day().unwrap_or(today);
    choices.push(LaterChoice {
        label: "Tomorrow",
        when: format!("{} {}", short_day(tomorrow.weekday()), clock(MORNING)),
        at: tomorrow.with_time(MORNING),
    });
    let monday = next(today, Weekday::Monday);
    if monday != tomorrow {
        choices.push(LaterChoice {
            label: "Monday",
            when: clock(MORNING),
            at: monday.with_time(MORNING),
        });
    }
    choices
}

/// Why typed text isn't a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WhenError {
    #[error("Say when, like “tomorrow 9:00”, “fri 14:30” or “in 2 h”")]
    Unclear,
    #[error("That time has passed")]
    Past,
}

/// A time typed for "Pick a time…", read at `now`:
/// - `14:30` or `at 14:30` (today, or tomorrow once it has passed today), `9` (9:00),
///   `9am`, `5pm`;
/// - `tomorrow 9:00`, `today 17:00`;
/// - `tonight` (20:00), `tonight at 9` (21:00), `tonight at 1` (01:00, after midnight);
/// - a weekday, `fri 14:30` or `friday` (the next one, 09:00 if no time);
/// - a date, `2026-12-24 10:00`, `24.12. 10:00` / `24.12.2026 10:00`, or `24 Dec 10:00` /
///   `Fri 8 January 2027, 10:00`;
/// - `in 30 min`, `in 2 h`, `in 3 days`.
pub fn parse_when(text: &str, now: PrimitiveDateTime) -> Result<PrimitiveDateTime, WhenError> {
    let text = text.to_lowercase().replace(',', " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let at = match words.as_slice() {
        [] => return Err(WhenError::Unclear),
        ["in", rest @ ..] => in_from(rest, now)?,
        ["tonight", rest @ ..] => tonight(rest, now)?,
        words if day_first(words, now).is_some() => {
            let (date, rest) = day_first(words, now).ok_or(WhenError::Unclear)?;
            date.with_time(time_of(rest)?.unwrap_or(MORNING))
        }
        ["at", one] | [one] => {
            let time = clock_of(one).ok_or(WhenError::Unclear)?;
            let today = now.date().with_time(time);
            if today > now {
                today
            } else {
                now.date()
                    .next_day()
                    .ok_or(WhenError::Unclear)?
                    .with_time(time)
            }
        }
        _ => return Err(WhenError::Unclear),
    };
    if at <= now {
        return Err(WhenError::Past);
    }
    Ok(at)
}

/// `at` as said to the person at `now`: "today 17:00", "tomorrow 09:00", "Mon 09:00"
/// within a week, else "24 Dec 10:00" (with the year when it isn't this one).
pub fn describe(at: PrimitiveDateTime, now: PrimitiveDateTime) -> String {
    let (day, today) = (at.date(), now.date());
    let time = clock(at.time());
    let days = (day - today).whole_days();
    match days {
        0 => format!("today {time}"),
        1 => format!("tomorrow {time}"),
        2..=6 => format!("{} {time}", short_day(day.weekday())),
        _ if day.year() == today.year() => {
            format!("{} {} {time}", day.day(), short_month(day.month()))
        }
        _ => format!(
            "{} {} {} {time}",
            day.day(),
            short_month(day.month()),
            day.year()
        ),
    }
}

/// `at` as typed back into a form: a date and time [`parse_when`] reads.
pub fn typed(at: PrimitiveDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        clock(at.time())
    )
}

fn in_from(words: &[&str], now: PrimitiveDateTime) -> Result<PrimitiveDateTime, WhenError> {
    // "2h", "2 h", "30min", "30 minutes".
    let joined = words.concat();
    let digits: String = joined.chars().take_while(char::is_ascii_digit).collect();
    let unit = &joined[digits.len()..];
    let n: i64 = digits.parse().map_err(|_| WhenError::Unclear)?;
    let step = match unit {
        "m" | "min" | "mins" | "minute" | "minutes" => Duration::minutes(1),
        "h" | "hr" | "hrs" | "hour" | "hours" => Duration::hours(1),
        "d" | "day" | "days" => Duration::days(1),
        _ => return Err(WhenError::Unclear),
    };
    now.checked_add(step * n.min(400 * 24 * 60) as i32)
        .ok_or(WhenError::Unclear)
}

/// The evening of today, or the night after it: an hour said without am or pm is the one
/// that's at night.
fn tonight(rest: &[&str], now: PrimitiveDateTime) -> Result<PrimitiveDateTime, WhenError> {
    let (Some(time), Some(word)) = (time_of(rest)?, rest.last()) else {
        return Ok(now.date().with_time(EVENING));
    };
    let (hour, bare) = (time.hour(), !word.ends_with('m'));
    let (days, hour) = match hour {
        0..=4 => (1, hour),
        12 if bare => (1, 0),
        5..=11 if bare => (0, hour + 12),
        5..=12 => return Err(WhenError::Unclear),
        _ => (0, hour),
    };
    let time = time.replace_hour(hour).map_err(|_| WhenError::Unclear)?;
    let day = now.date().checked_add(Duration::days(days));
    Ok(day.ok_or(WhenError::Unclear)?.with_time(time))
}

/// The day `words` start with, and the words after it.
fn day_first<'a, 'w>(
    words: &'a [&'w str],
    now: PrimitiveDateTime,
) -> Option<(Date, &'a [&'w str])> {
    let named = |words| named_date(words, now.date());
    if let Some(found) = named(words) {
        return Some(found);
    }
    let (first, rest) = words.split_first()?;
    let day = day_of(first, now)?;
    match (weekday_of(first), named(rest)) {
        // "Fri 8 January": the date says which Friday, if it is one.
        (Some(weekday), Some((date, rest))) => (date.weekday() == weekday).then_some((date, rest)),
        _ => Some((day, rest)),
    }
}

/// `24 dec`, `dec 24`, `24. december 2026` or `24th dec` at the start of `words` (this
/// year's, or next year's once passed), and the words after it.
fn named_date<'a, 'w>(words: &'a [&'w str], today: Date) -> Option<(Date, &'a [&'w str])> {
    let [first, second, rest @ ..] = words else {
        return None;
    };
    let (day, month) = match (month_of(first), month_of(second)) {
        (None, Some(month)) => (day_number(first)?, month),
        (Some(month), None) => (day_number(second)?, month),
        _ => return None,
    };
    let year = (rest.first()).filter(|word| word.len() == 4 && word.parse::<u16>().is_ok());
    match year {
        Some(year) => {
            let date = Date::from_calendar_date(year.parse().ok()?, month, day).ok()?;
            Some((date, &rest[1..]))
        }
        None => Some((this_or_next_year(day, month, today)?, rest)),
    }
}

/// The day of a month: `24`, `24.` or `24th`.
fn day_number(word: &str) -> Option<u8> {
    let digits = word.trim_end_matches(|c: char| c == '.' || c.is_ascii_alphabetic());
    let ending = &word[digits.len()..];
    let fits = matches!(ending, "" | "." | "st" | "nd" | "rd" | "th");
    fits.then(|| digits.parse().ok()).flatten()
}

fn month_of(word: &str) -> Option<time::Month> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let word = word.trim_end_matches('.');
    if word.len() < 3 {
        return None;
    }
    let at = MONTHS.iter().position(|name| name.starts_with(word))?;
    time::Month::try_from(u8::try_from(at + 1).ok()?).ok()
}

/// That day this year, or next year's once it has passed.
fn this_or_next_year(day: u8, month: time::Month, today: Date) -> Option<Date> {
    let of = |year| Date::from_calendar_date(year, month, day).ok();
    match of(today.year()) {
        Some(this) if this >= today => Some(this),
        _ => of(today.year() + 1),
    }
}

/// A day word: today, tomorrow, a weekday (the next one, never today), or a date.
fn day_of(word: &str, now: PrimitiveDateTime) -> Option<Date> {
    let today = now.date();
    match word {
        "today" => return Some(today),
        "tomorrow" | "tmr" | "tmrw" => return today.next_day(),
        _ => {}
    }
    if let Some(day) = weekday_of(word) {
        return Some(next(today, day));
    }
    date_of(word, today)
}

fn weekday_of(word: &str) -> Option<Weekday> {
    const DAYS: [(&str, Weekday); 7] = [
        ("monday", Weekday::Monday),
        ("tuesday", Weekday::Tuesday),
        ("wednesday", Weekday::Wednesday),
        ("thursday", Weekday::Thursday),
        ("friday", Weekday::Friday),
        ("saturday", Weekday::Saturday),
        ("sunday", Weekday::Sunday),
    ];
    if word.len() < 3 {
        return None;
    }
    DAYS.iter()
        .find(|(name, _)| name.starts_with(word))
        .map(|(_, day)| *day)
}

/// `2026-12-24`, or `24.12.` / `24.12.2026` (this year's, or next year's once passed).
fn date_of(word: &str, today: Date) -> Option<Date> {
    let number = |s: &str| s.parse::<i32>().ok();
    if let [y, m, d] = word.split('-').collect::<Vec<_>>().as_slice() {
        let month = time::Month::try_from(u8::try_from(number(m)?).ok()?).ok()?;
        return Date::from_calendar_date(number(y)?, month, u8::try_from(number(d)?).ok()?).ok();
    }
    let parts: Vec<&str> = word.trim_end_matches('.').split('.').collect();
    let (d, m, y) = match parts.as_slice() {
        [d, m] => (*d, *m, None),
        [d, m, y] => (*d, *m, Some(number(y)?)),
        _ => return None,
    };
    let month = time::Month::try_from(u8::try_from(number(m)?).ok()?).ok()?;
    let day = u8::try_from(number(d)?).ok()?;
    match y {
        Some(year) => Date::from_calendar_date(year, month, day).ok(),
        None => this_or_next_year(day, month, today),
    }
}

/// The time after a day word, if one was given.
fn time_of(words: &[&str]) -> Result<Option<Time>, WhenError> {
    match words {
        [] => Ok(None),
        ["at", time] | [time] => clock_of(time).map(Some).ok_or(WhenError::Unclear),
        _ => Err(WhenError::Unclear),
    }
}

/// `14:30`, `9`, `9:05`, `9am`, `12pm`, `5.30pm`.
fn clock_of(word: &str) -> Option<Time> {
    let (word, half) = match (word.strip_suffix("am"), word.strip_suffix("pm")) {
        (Some(w), _) => (w, Some(false)),
        (_, Some(w)) => (w, Some(true)),
        _ => (word, None),
    };
    let (h, m) = match word.split_once([':', '.']) {
        Some((h, m)) if m.len() == 2 => (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?),
        Some(_) => return None,
        None => (word.parse::<u8>().ok()?, 0),
    };
    let h = match half {
        None => h,
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(false) => h % 12,
        Some(true) => h % 12 + 12,
    };
    Time::from_hms(h, m, 0).ok()
}

/// The next `day` after `today`, never `today` itself.
fn next(today: Date, day: Weekday) -> Date {
    let mut date = today.next_day().unwrap_or(today);
    while date.weekday() != day {
        date = date.next_day().unwrap_or(date);
    }
    date
}

fn clock(time: Time) -> String {
    format!("{:02}:{:02}", time.hour(), time.minute())
}

fn short_day(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "Mon",
        Weekday::Tuesday => "Tue",
        Weekday::Wednesday => "Wed",
        Weekday::Thursday => "Thu",
        Weekday::Friday => "Fri",
        Weekday::Saturday => "Sat",
        Weekday::Sunday => "Sun",
    }
}

fn short_month(month: time::Month) -> &'static str {
    const NAMES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    NAMES[usize::from(u8::from(month)) - 1]
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    /// A Wednesday afternoon.
    const NOW: PrimitiveDateTime = datetime!(2026-12-16 14:10);

    fn choices(now: PrimitiveDateTime) -> Vec<(&'static str, String, PrimitiveDateTime)> {
        later_choices(now)
            .into_iter()
            .map(|c| (c.label, c.when, c.at))
            .collect()
    }

    #[test]
    fn the_quick_choices_follow_the_clock_and_the_week() {
        assert_eq!(
            choices(NOW),
            [
                ("Later today", "17:00".into(), datetime!(2026-12-16 17:00)),
                ("Tomorrow", "Thu 09:00".into(), datetime!(2026-12-17 9:00)),
                ("Monday", "09:00".into(), datetime!(2026-12-21 9:00)),
            ]
        );
        // Too close to 17:00 for "later today".
        let late = choices(datetime!(2026-12-16 16:40));
        assert_eq!(late[0].0, "Tomorrow");
        // On a Sunday, Monday is tomorrow: said once.
        let sunday = choices(datetime!(2026-12-20 10:00));
        let labels: Vec<_> = sunday.iter().map(|c| c.0).collect();
        assert_eq!(labels, ["Later today", "Tomorrow"]);
        assert_eq!(sunday[1].1, "Mon 09:00");
        // On a Monday, next Monday is a week away.
        let monday = choices(datetime!(2026-12-21 20:00));
        assert_eq!(monday.last().unwrap().2, datetime!(2026-12-28 9:00));
    }

    #[test]
    fn typed_times_are_read_as_people_write_them() {
        let read = |s: &str| parse_when(s, NOW);
        assert_eq!(read("17:30"), Ok(datetime!(2026-12-16 17:30)));
        assert_eq!(read("9:00"), Ok(datetime!(2026-12-17 9:00)), "passed today");
        assert_eq!(read("9"), Ok(datetime!(2026-12-17 9:00)));
        assert_eq!(read("5pm"), Ok(datetime!(2026-12-16 17:00)));
        assert_eq!(read("12am"), Ok(datetime!(2026-12-17 0:00)));
        assert_eq!(read("tomorrow 8:15"), Ok(datetime!(2026-12-17 8:15)));
        assert_eq!(read("Tomorrow"), Ok(datetime!(2026-12-17 9:00)));
        assert_eq!(read("today at 18:00"), Ok(datetime!(2026-12-16 18:00)));
        assert_eq!(read("fri 14:30"), Ok(datetime!(2026-12-18 14:30)));
        assert_eq!(
            read("wednesday"),
            Ok(datetime!(2026-12-23 9:00)),
            "never today"
        );
        assert_eq!(read("2027-01-04 10:00"), Ok(datetime!(2027-01-04 10:00)));
        assert_eq!(read("24.12. 10:00"), Ok(datetime!(2026-12-24 10:00)));
        assert_eq!(read("1.3."), Ok(datetime!(2027-03-01 9:00)), "next year's");
        assert_eq!(read("at 20:00"), Ok(datetime!(2026-12-16 20:00)));
        assert_eq!(read("at 9"), Ok(datetime!(2026-12-17 9:00)));
        for (typed, at) in [
            ("tonight", datetime!(2026-12-16 20:00)),
            ("tonight 20:30", datetime!(2026-12-16 20:30)),
            ("Tonight at 20:30", datetime!(2026-12-16 20:30)),
            ("tonight at 9", datetime!(2026-12-16 21:00)),
            ("tonight at 9:30pm", datetime!(2026-12-16 21:30)),
            ("tonight at 12", datetime!(2026-12-17 0:00)),
            ("tonight at 1am", datetime!(2026-12-17 1:00)),
            ("tonight at 00:30", datetime!(2026-12-17 0:30)),
        ] {
            assert_eq!(read(typed), Ok(at), "{typed}");
        }
        assert_eq!(read("in 30 min"), Ok(datetime!(2026-12-16 14:40)));
        assert_eq!(read("in 2h"), Ok(datetime!(2026-12-16 16:10)));
        assert_eq!(read("in 3 days"), Ok(datetime!(2026-12-19 14:10)));
    }

    #[test]
    fn a_date_is_read_with_its_month_in_words() {
        let eve = Ok(datetime!(2026-12-24 20:00));
        for text in [
            "24 Dec 20:00",
            "dec 24 20:00",
            "24. december 2026 at 20:00",
            "24th dec 8pm",
            "Thu 24 December, 20:00",
        ] {
            assert_eq!(parse_when(text, NOW), eve, "{text}");
        }
        assert_eq!(parse_when("24 dec", NOW), Ok(datetime!(2026-12-24 9:00)));
        assert_eq!(
            parse_when("8 jan 20:00", NOW),
            Ok(datetime!(2027-01-08 20:00)),
            "the next one, next year"
        );
        assert_eq!(
            parse_when("29 feb 2028", NOW),
            Ok(datetime!(2028-02-29 9:00))
        );
        for text in ["fri 24 dec 20:00", "31 june", "24 de", "24x dec", "dec"] {
            assert_eq!(parse_when(text, NOW), Err(WhenError::Unclear), "{text}");
        }
        assert_eq!(parse_when("24 dec 2025", NOW), Err(WhenError::Past));
    }

    #[test]
    fn unclear_or_passed_times_are_refused() {
        let read = |s: &str| parse_when(s, NOW);
        for unclear in [
            "",
            "soon",
            "25:00",
            "9:5",
            "13pm",
            "fr 9:00",
            "in two hours",
            "tomorrow at",
            "tonight at",
            "tonight at 9am",
        ] {
            assert_eq!(read(unclear), Err(WhenError::Unclear), "{unclear:?}");
        }
        assert_eq!(read("today 9:00"), Err(WhenError::Past));
        assert_eq!(read("2026-12-01 10:00"), Err(WhenError::Past));
    }

    #[test]
    fn a_time_is_said_relative_to_now() {
        assert_eq!(describe(datetime!(2026-12-16 17:00), NOW), "today 17:00");
        assert_eq!(describe(datetime!(2026-12-17 9:00), NOW), "tomorrow 09:00");
        assert_eq!(describe(datetime!(2026-12-21 9:00), NOW), "Mon 09:00");
        assert_eq!(describe(datetime!(2026-12-24 10:00), NOW), "24 Dec 10:00");
        assert_eq!(
            describe(datetime!(2027-01-04 10:00), NOW),
            "4 Jan 2027 10:00"
        );
        let at = datetime!(2027-01-04 10:05);
        assert_eq!(parse_when(&typed(at), NOW), Ok(at), "typed back as read");
    }
}
