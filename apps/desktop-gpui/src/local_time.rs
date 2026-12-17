//! The person's wall-clock time, in the system's time zone: what client-core's local
//! dates and times (sending later, #165) mean as instants, and back. jiff knows the
//! zone's rules, so a time across a daylight-saving change still lands where it says.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use time::{OffsetDateTime, PrimitiveDateTime};

/// Now, on the wall clock.
pub(crate) fn now() -> PrimitiveDateTime {
    civil_to_time(jiff::Zoned::now().datetime()).unwrap_or(PrimitiveDateTime::MIN)
}

/// The instant `at` on the wall clock is, in the system's zone; `None` if it can't be.
pub(crate) fn instant(at: PrimitiveDateTime) -> Option<OffsetDateTime> {
    instant_in(at, &TimeZone::system())
}

/// `at` on the wall clock, in the system's zone.
pub(crate) fn wall_clock(at: OffsetDateTime) -> PrimitiveDateTime {
    wall_clock_in(at, &TimeZone::system()).unwrap_or(PrimitiveDateTime::MIN)
}

/// The system zone's offset from UTC now, in minutes (for times a server reads in
/// words).
pub(crate) fn offset_minutes() -> i16 {
    i16::try_from(jiff::Zoned::now().offset().seconds() / 60).unwrap_or(0)
}

/// A time typed in words ("tomorrow 9:00") as the RFC 3339 instant it is here, so it
/// lands right across a daylight-saving change; `None` if it doesn't read as one.
pub(crate) fn typed_instant(typed: &str) -> Option<String> {
    let at = yapp_client_core::scheduled::when::parse_when(typed, now()).ok()?;
    instant(at)?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

fn instant_in(at: PrimitiveDateTime, tz: &TimeZone) -> Option<OffsetDateTime> {
    let civil = DateTime::new(
        i16::try_from(at.year()).ok()?,
        i8::try_from(u8::from(at.month())).ok()?,
        i8::try_from(at.day()).ok()?,
        i8::try_from(at.hour()).ok()?,
        i8::try_from(at.minute()).ok()?,
        i8::try_from(at.second()).ok()?,
        0,
    )
    .ok()?;
    let stamp = civil.to_zoned(tz.clone()).ok()?.timestamp();
    OffsetDateTime::from_unix_timestamp(stamp.as_second()).ok()
}

fn wall_clock_in(at: OffsetDateTime, tz: &TimeZone) -> Option<PrimitiveDateTime> {
    let stamp = jiff::Timestamp::from_second(at.unix_timestamp()).ok()?;
    civil_to_time(stamp.to_zoned(tz.clone()).datetime())
}

fn civil_to_time(dt: DateTime) -> Option<PrimitiveDateTime> {
    let month = time::Month::try_from(u8::try_from(dt.month()).ok()?).ok()?;
    let date =
        time::Date::from_calendar_date(i32::from(dt.year()), month, u8::try_from(dt.day()).ok()?)
            .ok()?;
    let clock = time::Time::from_hms(
        u8::try_from(dt.hour()).ok()?,
        u8::try_from(dt.minute()).ok()?,
        u8::try_from(dt.second()).ok()?,
    )
    .ok()?;
    Some(PrimitiveDateTime::new(date, clock))
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn a_wall_clock_time_is_its_zones_instant_across_summer_time() {
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        let winter = datetime!(2026-12-17 9:00);
        let instant = instant_in(winter, &berlin).unwrap();
        assert_eq!(instant, datetime!(2026-12-17 8:00 UTC));
        assert_eq!(wall_clock_in(instant, &berlin), Some(winter));
        let summer = datetime!(2027-07-01 9:00);
        assert_eq!(
            instant_in(summer, &berlin).unwrap(),
            datetime!(2027-07-01 7:00 UTC)
        );
    }
}
