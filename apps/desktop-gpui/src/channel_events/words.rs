//! What an event says of its time, on your clock and in plain words: "Fri 8 January,
//! 20:00–23:00", "in 3 days", and where its maker is on another clock, "19:00 in London,
//! where Ada made it". A date and time are never said without saying whose clock it is.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use time::OffsetDateTime;
use yapp_domain::{RemindBefore, ZoneName};
use yapp_protocol::channel_events::{EventDateDto, EventDto, MyEventDto};
use yapp_protocol::http::UserDto;

use crate::blocking::shown_name;

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// How long an event may be, as offered.
pub(crate) const LENGTHS: [u32; 11] = [30, 60, 90, 120, 180, 240, 360, 480, 1440, 2880, 4320];

/// The lengths to offer when it's `current`: [`LENGTHS`], with `current` in its place if
/// it isn't among them.
pub(crate) fn lengths(current: u32) -> Vec<u32> {
    let mut all = LENGTHS.to_vec();
    if let Err(at) = all.binary_search(&current) {
        all.insert(at, current);
    }
    all
}

/// `minutes` as people say it: "1 h 30 min", "2 days".
pub(crate) fn length(minutes: u32) -> String {
    let (days, hours, rest) = (minutes / 1440, minutes % 1440 / 60, minutes % 60);
    let days = match days {
        0 => None,
        1 => Some("1 day".to_owned()),
        n => Some(format!("{n} days")),
    };
    let hours = (hours > 0).then(|| format!("{hours} h"));
    let rest = (rest > 0).then(|| format!("{rest} min"));
    let parts: Vec<String> = [days, hours, rest].into_iter().flatten().collect();
    parts.join(" ")
}

fn on(at: OffsetDateTime, tz: &TimeZone) -> Zoned {
    let stamp = Timestamp::from_second(at.unix_timestamp()).unwrap_or_default();
    stamp.to_zoned(tz.clone())
}

fn clock(at: &Zoned) -> String {
    format!("{:02}:{:02}", at.hour(), at.minute())
}

/// "Fri 8 January", with the year unless it's this one's.
fn day(date: Date, today: Date) -> String {
    match date.year() == today.year() {
        true => date.strftime("%a %-d %B").to_string(),
        false => date.strftime("%a %-d %B %Y").to_string(),
    }
}

/// Whether `event` has started by `now`.
pub(crate) fn has_started(event: &EventDto, now: OffsetDateTime) -> bool {
    event.dates.first().is_some_and(|d| d.starts_at <= now)
}

/// What tells you that the event called `name`, one you answered, starts soon, or that it
/// has `started`. It comes without a name if you blocked its maker.
pub(crate) fn coming_up(name: &str, started: bool) -> String {
    match (name, started) {
        ("", false) => "An event starts soon".to_owned(),
        ("", true) => "An event is on now".to_owned(),
        (name, false) => format!("Coming up: {name}"),
        (name, true) => format!("On now: {name}"),
    }
}

/// When `date` of an event of `minutes` is, on the clock of `tz`: "Fri 8 January,
/// 20:00–23:00", or with both days if it goes on past the night.
pub(crate) fn when(
    date: &EventDateDto,
    minutes: u32,
    now: OffsetDateTime,
    tz: &TimeZone,
) -> String {
    let end = date.starts_at + time::Duration::minutes(i64::from(minutes));
    let (from, to, today) = (on(date.starts_at, tz), on(end, tz), on(now, tz).date());
    let start = format!("{}, {}", day(from.date(), today), clock(&from));
    // Until some time before noon the day after is still that evening.
    let same_night = from.date().tomorrow().ok() == Some(to.date()) && to.hour() < 12;
    match from.date() == to.date() || (same_night && minutes < 1440) {
        true => format!("{start}–{}", clock(&to)),
        false => format!("{start} – {}, {}", day(to.date(), today), clock(&to)),
    }
}

/// One moment: "Fri 8 January, 20:00".
pub(crate) fn moment(at: OffsetDateTime, now: OffsetDateTime, tz: &TimeZone) -> String {
    let (at, today) = (on(at, tz), on(now, tz).date());
    format!("{}, {}", day(at.date(), today), clock(&at))
}

/// How far off it is: "in 3 days", "tomorrow", "in 2 h", "on now", "over".
pub(crate) fn away(
    date: &EventDateDto,
    minutes: u32,
    now: OffsetDateTime,
    tz: &TimeZone,
) -> String {
    let left = (date.starts_at - now).whole_seconds();
    if left <= 0 {
        let on_now = left > -i64::from(minutes) * MINUTE;
        return if on_now { "on now" } else { "over" }.to_owned();
    }
    let days = on(now, tz)
        .date()
        .until(on(date.starts_at, tz).date())
        .map_or(0, |span| span.get_days());
    match days {
        _ if left < HOUR => format!("in {} min", (left / MINUTE).max(1)),
        _ if left < 12 * HOUR => format!("in {} h", left / HOUR),
        0 => "today".to_owned(),
        1 => "tomorrow".to_owned(),
        n => format!("in {} days", i64::from(n).max(left / DAY)),
    }
}

/// When [`away`] says something else of `date`: with each minute, then each hour, then each
/// day less, when it starts and when it's over. `None` after that.
pub(crate) fn next_change(
    date: &EventDateDto,
    minutes: u32,
    now: OffsetDateTime,
    tz: &TimeZone,
) -> Option<OffsetDateTime> {
    let left = (date.starts_at - now).whole_seconds();
    if left <= 0 {
        let end = date.starts_at + time::Duration::minutes(i64::from(minutes));
        return (end > now).then_some(end);
    }
    // Just after as many whole `unit`s are left as now.
    let one_less = |unit: i64| {
        let whole = time::Duration::seconds(left / unit * unit);
        date.starts_at - whole + time::Duration::MILLISECOND
    };
    match left {
        _ if left < 2 * MINUTE => Some(date.starts_at),
        _ if left < HOUR => Some(one_less(MINUTE)),
        _ if left < 12 * HOUR => Some(one_less(HOUR)),
        _ => {
            let in_hours = date.starts_at - time::Duration::hours(12) + time::Duration::MILLISECOND;
            let midnight = on(now, tz)
                .tomorrow()
                .and_then(|day| day.start_of_day())
                .ok();
            let midnight = midnight.and_then(|at| {
                OffsetDateTime::from_unix_timestamp(at.timestamp().as_second()).ok()
            });
            Some(midnight.map_or(in_hours, |at| at.min(in_hours)))
        }
    }
}

/// The time on the maker's clock, if yours says another: "19:00 in London, where Ada made
/// it".
pub(crate) fn elsewhere(event: &EventDto, date: &EventDateDto, tz: &TimeZone) -> Option<String> {
    let zone = &event.starts.zone;
    let there = on(date.starts_at, &TimeZone::get(zone).ok()?);
    let here = on(date.starts_at, tz);
    if there.datetime() == here.datetime() {
        return None;
    }
    let place = ZoneName::parse(zone).ok()?.place();
    let day = match there.date() == here.date() {
        true => String::new(),
        false => there.strftime("%a ").to_string(),
    };
    let who = shown_name(&event.made_by);
    Some(format!(
        "{day}{} in {place}, where {who} made it",
        clock(&there)
    ))
}

/// Who's going, for the line under the time: "Nobody yet", "Ada and Bo are going", "Ada,
/// Bo and 7 more are going".
pub(crate) fn going(date: &EventDateDto) -> String {
    let names: Vec<&str> = date.going.iter().map(shown_name).collect();
    let count = usize::try_from(date.going_count).unwrap_or(usize::MAX);
    let rest = |shown: usize| count.saturating_sub(shown);
    match names.as_slice() {
        _ if count == 0 => "Nobody has said they’re going yet".to_owned(),
        [] => format!("{count} going"),
        [one] if count == 1 => format!("{one} is going"),
        [one] => format!("{one} and {} more are going", rest(1)),
        [one, two] if count == 2 => format!("{one} and {two} are going"),
        [one, two, ..] => format!("{one}, {two} and {} more are going", rest(2)),
    }
}

/// What `mine` is to you, in a word or two for a list.
pub(crate) fn yours(mine: Option<&MyEventDto>) -> Option<&'static str> {
    let mine = mine?;
    match (mine.going.is_empty(), mine.asked_again.is_empty()) {
        (false, _) => Some("Going"),
        (_, false) => Some("Still coming?"),
        _ if mine.interested => Some("Interested"),
        _ => None,
    }
}

/// How long before it you're reminded, as a choice.
pub(crate) fn remind_choice(remind: RemindBefore) -> &'static str {
    match remind {
        RemindBefore::TenMinutes => "10 minutes before",
        RemindBefore::Hour => "An hour before",
        RemindBefore::Day => "A day before",
        RemindBefore::Never => "Don’t remind me",
        RemindBefore::Unknown => "As set in a newer app",
    }
}

/// All of `people`, for a screen reader.
pub(crate) fn everyone(people: &[UserDto]) -> String {
    let names: Vec<&str> = people.iter().map(shown_name).collect();
    names.join(", ")
}

/// What it says to a screen reader in a list: its name, when, how many go, and what's yours.
pub(crate) fn spoken(event: &EventDto, now: OffsetDateTime, tz: &TimeZone) -> String {
    let going = (event.dates.first()).map(|date| format!(", {} going", date.going_count));
    said_with(event, going, now, tz)
}

/// What its card in the chat says: who goes too, as the card shows it.
pub(crate) fn spoken_in_chat(event: &EventDto, now: OffsetDateTime, tz: &TimeZone) -> String {
    let date = event.dates.first().filter(|_| !event.cancelled);
    let going = date.map(|date| format!(". {}", going(date)));
    format!("Event: {}", said_with(event, going, now, tz))
}

fn said_with(
    event: &EventDto,
    going: Option<String>,
    now: OffsetDateTime,
    tz: &TimeZone,
) -> String {
    let mut said = event.name.clone();
    if event.cancelled {
        said.push_str(", cancelled");
    }
    if let Some(date) = event.dates.first() {
        said.push_str(&format!(
            ", {}, {}",
            when(date, event.minutes, now, tz),
            away(date, event.minutes, now, tz),
        ));
    }
    said.push_str(&going.unwrap_or_default());
    if let Some(yours) = yours(event.mine.as_ref()) {
        said.push_str(&format!(". You: {yours}"));
    }
    said
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::super::testing::{an_event, person};
    use super::*;

    const NOW: OffsetDateTime = datetime!(2026-12-23 12:00 UTC);

    fn oslo() -> TimeZone {
        TimeZone::get("Europe/Oslo").unwrap()
    }

    fn date(starts_at: OffsetDateTime) -> EventDateDto {
        an_event("x", starts_at).dates.remove(0)
    }

    #[test]
    fn a_time_is_on_your_clock_with_the_year_only_when_its_another() {
        let evening = date(datetime!(2026-12-30 19:00 UTC));
        assert_eq!(
            when(&evening, 180, NOW, &oslo()),
            "Wed 30 December, 20:00–23:00"
        );
        let friday = date(datetime!(2027-01-08 19:00 UTC));
        assert_eq!(
            when(&friday, 180, NOW, &oslo()),
            "Fri 8 January 2027, 20:00–23:00"
        );
        // Past midnight is still that night; a weekend has two days.
        assert_eq!(
            when(&evening, 360, NOW, &oslo()),
            "Wed 30 December, 20:00–02:00"
        );
        assert_eq!(
            when(&evening, 1440, NOW, &oslo()),
            "Wed 30 December, 20:00 – Thu 31 December, 20:00"
        );
    }

    #[test]
    fn how_far_off_it_is() {
        let says = |starts_at| away(&date(starts_at), 60, NOW, &oslo());
        assert_eq!(says(datetime!(2026-12-23 12:00:30 UTC)), "in 1 min");
        assert_eq!(says(datetime!(2026-12-23 12:59 UTC)), "in 59 min");
        assert_eq!(says(datetime!(2026-12-23 14:10 UTC)), "in 2 h");
        assert_eq!(says(datetime!(2026-12-24 11:00 UTC)), "tomorrow");
        assert_eq!(says(datetime!(2026-12-26 11:00 UTC)), "in 3 days");
        assert_eq!(says(datetime!(2026-12-23 11:30 UTC)), "on now");
        assert_eq!(says(datetime!(2026-12-23 11:00 UTC)), "over");
    }

    /// From one change to the next, each says something else, and nothing changed between.
    #[test]
    fn it_says_when_it_will_say_something_else() {
        let party = date(datetime!(2026-12-25 11:30 UTC));
        let says = |now| away(&party, 60, now, &oslo());
        let (mut now, mut said) = (NOW, vec![says(NOW)]);
        while let Some(next) = next_change(&party, 60, now, &oslo()) {
            assert!(next > now);
            let before = next - time::Duration::SECOND;
            if before > now {
                assert_eq!(says(before), says(now), "until {next}");
            }
            now = next;
            if said.last() != Some(&says(now)) {
                said.push(says(now));
            }
        }
        assert_eq!(said[..4], ["in 2 days", "tomorrow", "today", "in 11 h"]);
        assert_eq!(said[13..16], ["in 1 h", "in 59 min", "in 58 min"]);
        assert_eq!(said[said.len() - 3..], ["in 1 min", "on now", "over"]);
        assert_eq!(now, party.starts_at + time::Duration::HOUR);
    }

    #[test]
    fn the_makers_clock_is_said_only_when_it_says_something_else() {
        let mut event = an_event("Board games", datetime!(2027-01-08 19:00 UTC));
        event.starts.zone = "Europe/London".into();
        let says = |event: &EventDto, tz: &str| {
            elsewhere(event, &event.dates[0], &TimeZone::get(tz).unwrap())
        };
        assert_eq!(
            says(&event, "Europe/Oslo").as_deref(),
            Some("19:00 in London, where Ada made it")
        );
        assert_eq!(says(&event, "Europe/Lisbon"), None, "the same time");
        assert_eq!(
            says(&event, "Asia/Tokyo").as_deref(),
            Some("Fri 19:00 in London, where Ada made it"),
            "a day later there"
        );
    }

    #[test]
    fn whos_going_names_two_and_counts_the_rest() {
        let mut d = date(NOW);
        assert_eq!(going(&d), "Nobody has said they’re going yet");
        d.going = vec![person("Ada"), person("Bo"), person("Cy")];
        d.going_count = 9;
        assert_eq!(going(&d), "Ada, Bo and 7 more are going");
        (d.going_count, d.going) = (1, vec![person("Ada")]);
        assert_eq!(going(&d), "Ada is going");
    }

    #[test]
    fn its_message_says_who_goes_and_a_list_how_many() {
        let mut event = an_event("Games", datetime!(2026-12-30 19:00 UTC));
        let d = &mut event.dates[0];
        (d.going_count, d.going) = (9, vec![person("Ada"), person("Bo"), person("Cy")]);
        event.mine.as_mut().unwrap().interested = true;
        let when = "Wed 30 December, 20:00–21:00, in 7 days";
        assert_eq!(
            spoken_in_chat(&event, NOW, &oslo()),
            format!("Event: Games, {when}. Ada, Bo and 7 more are going. You: Interested")
        );
        assert_eq!(
            spoken(&event, NOW, &oslo()),
            format!("Games, {when}, 9 going. You: Interested")
        );
        // Called off, the card doesn't show who would have gone.
        event.cancelled = true;
        let said = spoken_in_chat(&event, NOW, &oslo());
        assert!(!said.contains("going"), "{said}");
    }

    #[test]
    fn lengths_are_said_plainly_and_one_set_elsewhere_is_offered() {
        assert_eq!(length(30), "30 min");
        assert_eq!(length(90), "1 h 30 min");
        assert_eq!(length(2880), "2 days");
        assert_eq!(lengths(60), LENGTHS);
        assert_eq!(lengths(45)[..3], [30, 45, 60]);
    }
}
