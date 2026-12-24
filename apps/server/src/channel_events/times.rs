//! When an event really starts, from what its maker wrote: a day, a clock time and a zone
//! ([`EventTime`]). Always worked out from those for each day, never by adding to another
//! moment, so a clock change can't shift one. A time the clocks skip that night comes as
//! much later as they skip, and one they show twice is the first of the two, as calendars
//! do (RFC 5545).

use jiff::civil;
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_domain::{EventError, EventTime, ZoneName};

/// The moment `written` says, by the rules its zone has now. `UnknownZone` if this server
/// knows no such zone, `NoSuchTime` near the calendar's ends.
pub fn moment(written: &EventTime) -> Result<OffsetDateTime, EventError> {
    let (day, clock) = (written.day, written.clock);
    let on_the_clock = civil::DateTime::new(
        i16::try_from(day.year()).map_err(|_| EventError::NoSuchTime)?,
        u8::from(day.month()).cast_signed(),
        day.day().cast_signed(),
        clock.hour().cast_signed(),
        clock.minute().cast_signed(),
        0,
        0,
    );
    let rules = rules_of(&written.zone)?;
    let moment = on_the_clock
        .and_then(|at| rules.to_timestamp(at))
        .map_err(|_| EventError::NoSuchTime)?;
    OffsetDateTime::from_unix_timestamp(moment.as_second()).map_err(|_| EventError::NoSuchTime)
}

/// `zone` as the zone data spells it: `europe/oslo` is `Europe/Oslo`.
pub fn known_zone(zone: &ZoneName) -> Result<ZoneName, EventError> {
    let rules = rules_of(zone)?;
    ZoneName::parse(rules.iana_name().unwrap_or_default())
}

/// The rules of `zone`. Some systems list every zone twice more, under `right/` with leap
/// seconds and under `posix/`: neither is a name people use.
fn rules_of(zone: &ZoneName) -> Result<TimeZone, EventError> {
    let name = zone.as_str();
    if name.starts_with("right/") || name.starts_with("posix/") {
        return Err(EventError::UnknownZone);
    }
    TimeZone::get(name).map_err(|_| EventError::UnknownZone)
}

#[cfg(test)]
mod tests {
    use time::Duration;
    use time::macros::{date, datetime, time};
    use yapp_domain::ZoneName;

    use super::*;

    fn at(day: time::Date, clock: time::Time, zone: &str) -> OffsetDateTime {
        let zone = ZoneName::parse(zone).unwrap();
        moment(&EventTime { day, clock, zone }).unwrap()
    }

    /// 20:00 the week before, the day of and the week after each change of 2027.
    #[test]
    fn the_evening_stays_the_evening_through_both_changes_of_2027() {
        let evening = time!(20:00);
        for (zone, day, moment) in [
            // Europe changes on 28 March and 31 October.
            (
                "Europe/Oslo",
                date!(2027 - 03 - 21),
                datetime!(2027-03-21 19:00 UTC),
            ),
            (
                "Europe/Oslo",
                date!(2027 - 03 - 27),
                datetime!(2027-03-27 19:00 UTC),
            ),
            (
                "Europe/Oslo",
                date!(2027 - 03 - 28),
                datetime!(2027-03-28 18:00 UTC),
            ),
            (
                "Europe/Oslo",
                date!(2027 - 04 - 04),
                datetime!(2027-04-04 18:00 UTC),
            ),
            (
                "Europe/Oslo",
                date!(2027 - 10 - 30),
                datetime!(2027-10-30 18:00 UTC),
            ),
            (
                "Europe/Oslo",
                date!(2027 - 10 - 31),
                datetime!(2027-10-31 19:00 UTC),
            ),
            (
                "Europe/London",
                date!(2027 - 03 - 27),
                datetime!(2027-03-27 20:00 UTC),
            ),
            (
                "Europe/London",
                date!(2027 - 03 - 28),
                datetime!(2027-03-28 19:00 UTC),
            ),
            (
                "Europe/London",
                date!(2027 - 10 - 30),
                datetime!(2027-10-30 19:00 UTC),
            ),
            (
                "Europe/London",
                date!(2027 - 10 - 31),
                datetime!(2027-10-31 20:00 UTC),
            ),
            // The US on 14 March and 7 November.
            (
                "America/New_York",
                date!(2027 - 03 - 13),
                datetime!(2027-03-14 01:00 UTC),
            ),
            (
                "America/New_York",
                date!(2027 - 03 - 14),
                datetime!(2027-03-15 00:00 UTC),
            ),
            (
                "America/New_York",
                date!(2027 - 11 - 06),
                datetime!(2027-11-07 00:00 UTC),
            ),
            (
                "America/New_York",
                date!(2027 - 11 - 07),
                datetime!(2027-11-08 01:00 UTC),
            ),
            // Sydney the other way round: summer time ends on 4 April and starts on 3 October.
            (
                "Australia/Sydney",
                date!(2027 - 04 - 03),
                datetime!(2027-04-03 09:00 UTC),
            ),
            (
                "Australia/Sydney",
                date!(2027 - 04 - 04),
                datetime!(2027-04-04 10:00 UTC),
            ),
            (
                "Australia/Sydney",
                date!(2027 - 10 - 02),
                datetime!(2027-10-02 10:00 UTC),
            ),
            (
                "Australia/Sydney",
                date!(2027 - 10 - 03),
                datetime!(2027-10-03 09:00 UTC),
            ),
        ] {
            assert_eq!(at(day, evening, zone), moment, "{day} in {zone}");
        }
    }

    /// Between the two changes, New York is an hour nearer Oslo.
    #[test]
    fn an_evening_in_new_york_is_an_hour_earlier_in_oslo_for_two_weeks() {
        let clock = time!(14:00);
        let in_oslo = |day| {
            let there = at(day, clock, "America/New_York");
            (0..24)
                .find(|h| at(day, time::Time::from_hms(*h, 0, 0).unwrap(), "Europe/Oslo") == there)
        };
        assert_eq!(in_oslo(date!(2027 - 03 - 12)), Some(20));
        assert_eq!(in_oslo(date!(2027 - 03 - 19)), Some(19));
        assert_eq!(in_oslo(date!(2027 - 03 - 26)), Some(19));
        assert_eq!(in_oslo(date!(2027 - 04 - 02)), Some(20));
        assert_eq!(in_oslo(date!(2027 - 11 - 05)), Some(19));
        assert_eq!(in_oslo(date!(2027 - 11 - 12)), Some(20));
    }

    #[test]
    fn an_hour_the_clocks_skip_moves_on_by_it() {
        let half_past = time!(2:30);
        for (zone, day, moment) in [
            // 03:30 there, which is what the clock says an hour after 01:30.
            (
                "Europe/Oslo",
                date!(2027 - 03 - 28),
                datetime!(2027-03-28 01:30 UTC),
            ),
            (
                "America/New_York",
                date!(2027 - 03 - 14),
                datetime!(2027-03-14 07:30 UTC),
            ),
            (
                "Australia/Sydney",
                date!(2027 - 10 - 03),
                datetime!(2027-10-02 16:30 UTC),
            ),
        ] {
            assert_eq!(at(day, half_past, zone), moment, "{zone}");
            assert_eq!(at(day, time!(3:30), zone), moment, "{zone}");
        }
        let london = at(date!(2027 - 03 - 28), time!(1:30), "Europe/London");
        assert_eq!(london, datetime!(2027-03-28 01:30 UTC));
    }

    #[test]
    fn an_hour_that_comes_twice_is_the_first() {
        for (zone, day, clock, moment) in [
            (
                "Europe/Oslo",
                date!(2027 - 10 - 31),
                time!(2:30),
                datetime!(2027-10-31 00:30 UTC),
            ),
            (
                "Europe/London",
                date!(2027 - 10 - 31),
                time!(1:30),
                datetime!(2027-10-31 00:30 UTC),
            ),
            (
                "America/New_York",
                date!(2027 - 11 - 07),
                time!(1:30),
                datetime!(2027-11-07 05:30 UTC),
            ),
            (
                "Australia/Sydney",
                date!(2027 - 04 - 04),
                time!(2:30),
                datetime!(2027-04-03 15:30 UTC),
            ),
        ] {
            assert_eq!(at(day, clock, zone), moment, "{zone}");
        }
    }

    #[test]
    fn a_zone_without_changes_is_a_week_from_week_to_week() {
        let start = at(date!(2027 - 01 - 01), time!(20:00), "Asia/Tokyo");
        assert_eq!(start, datetime!(2027-01-01 11:00 UTC));
        let later = at(date!(2027 - 12 - 31), time!(20:00), "Asia/Tokyo");
        assert_eq!(later - start, Duration::weeks(52));
    }

    #[test]
    fn a_zone_has_one_spelling_and_an_unknown_one_is_refused() {
        let known =
            |z: &str| known_zone(&ZoneName::parse(z).unwrap()).map(|z| z.as_str().to_owned());
        assert_eq!(known("europe/oslo").unwrap(), "Europe/Oslo");
        assert_eq!(known("UTC").unwrap(), "UTC");
        for none in [
            "Europe/Atlantis",
            "Etc/Unknown",
            "Mars",
            "right/Europe/Oslo",
            "posix/UTC",
        ] {
            assert_eq!(known(none), Err(EventError::UnknownZone), "{none}");
        }
    }
}
