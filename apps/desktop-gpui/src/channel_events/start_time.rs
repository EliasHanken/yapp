//! When an event starts, as it's written into its dialog. It's read once, when it's
//! written: "20:00" typed at 19:58 is this evening, also if it's saved at 20:01, when it's
//! refused as gone by. Read back, it says what it becomes where the clocks change.

use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Timestamp, civil};
use time::{Date, Month, PrimitiveDateTime, Time};
use yapp_client_core::scheduled::when::{WhenError, parse_when};
use yapp_domain::ZoneName;
use yapp_protocol::channel_events::{EventDto, EventTimeDto};

/// The clock used if the computer doesn't say its own.
const NO_ZONE: &str = "Etc/UTC";

/// Whose clock the time is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clock {
    Yours,
    /// Another's, who made it.
    Makers,
    /// The computer doesn't say which is yours.
    Unknown,
}

pub(super) struct Starts {
    zone: String,
    tz: TimeZone,
    clock: Clock,
    /// When the event being changed starts: that stays, though it may have begun.
    had: Option<PrimitiveDateTime>,
    read: Result<PrimitiveDateTime, WhenError>,
}

impl Starts {
    /// Of a new event, on the clock of `own`, this computer's zone if it says one.
    pub(super) fn of_new(own: Option<&str>) -> Starts {
        let zone = own.unwrap_or(NO_ZONE);
        Starts {
            zone: zone.to_owned(),
            tz: TimeZone::get(zone).unwrap_or(TimeZone::UTC),
            clock: match own {
                Some(_) => Clock::Yours,
                None => Clock::Unknown,
            },
            had: None,
            read: Err(WhenError::Unclear),
        }
    }

    /// Of `event`, in the time zone it was made in.
    pub(super) fn of(event: &EventDto, own: Option<&str>) -> Starts {
        let had = start_of(event);
        Starts {
            clock: match own == Some(event.starts.zone.as_str()) {
                true => Clock::Yours,
                false => Clock::Makers,
            },
            had: Some(had),
            read: Ok(had),
            ..Starts::of_new(Some(&event.starts.zone))
        }
    }

    /// Read `text`, written at `now`.
    pub(super) fn read(&mut self, text: &str, now: Timestamp) {
        self.read = match self.had {
            Some(had) if text.trim() == written(had) => Ok(had),
            _ => parse_when(text.trim(), self.on_the_clock(now)),
        };
    }

    /// What was read, unless it's gone by at `now`.
    pub(super) fn at(&self, now: Timestamp) -> Result<PrimitiveDateTime, WhenError> {
        let at = self.read?;
        match self.becomes(at) {
            Some(moment) if moment <= now && self.had != Some(at) => Err(WhenError::Past),
            _ => Ok(at),
        }
    }

    /// The day and the time read, also if they're gone by.
    pub(super) fn last_read(&self) -> Option<PrimitiveDateTime> {
        self.read.ok()
    }

    pub(super) fn today(&self, now: Timestamp) -> Date {
        self.on_the_clock(now).date()
    }

    /// `at` to send.
    pub(super) fn to_send(&self, at: PrimitiveDateTime) -> EventTimeDto {
        EventTimeDto {
            day: at.date(),
            clock: at.time(),
            zone: self.zone.clone(),
        }
    }

    /// `at` read back: "Fri 8 January 2027, 20:00, your time (Oslo)", and what becomes of
    /// it if the clocks change over it.
    pub(super) fn said(&self, at: PrimitiveDateTime) -> String {
        let (whose, typed) = (self.whose(), clock(at.time()));
        let ambiguous = to_civil(at).map(|c| self.tz.to_ambiguous_timestamp(c).offset());
        match ambiguous {
            Some(AmbiguousOffset::Gap { .. }) => {
                let becomes = self.becomes(at).map_or(at, |m| self.on_the_clock(m));
                format!(
                    "{}, {whose}. The clocks skip {typed} that day.",
                    in_full(becomes)
                )
            }
            Some(AmbiguousOffset::Fold { .. }) => format!(
                "{}, {whose}. The clocks show {typed} twice that day: it’s the first.",
                in_full(at)
            ),
            _ => format!("{}, {whose}", in_full(at)),
        }
    }

    /// On whose clock it is, in words.
    pub(super) fn whose(&self) -> String {
        let place = ZoneName::parse(&self.zone).map_or_else(|_| "UTC".into(), |z| z.place());
        match self.clock {
            Clock::Yours => format!("your time ({place})"),
            Clock::Makers => format!("{place} time, as it was made"),
            Clock::Unknown => "UTC time, as this computer doesn’t say its time zone".to_owned(),
        }
    }

    /// The moment `at` is, as the server works it out: one the clocks skip comes as much
    /// later as they skip, and one they show twice is the first.
    fn becomes(&self, at: PrimitiveDateTime) -> Option<Timestamp> {
        self.tz.to_timestamp(to_civil(at)?).ok()
    }

    fn on_the_clock(&self, moment: Timestamp) -> PrimitiveDateTime {
        let on = moment.to_zoned(self.tz.clone()).datetime();
        from_civil(on).unwrap_or(PrimitiveDateTime::MIN)
    }
}

/// When `event` starts, as its maker wrote it.
pub(super) fn start_of(event: &EventDto) -> PrimitiveDateTime {
    PrimitiveDateTime::new(event.starts.day, event.starts.clock)
}

fn to_civil(at: PrimitiveDateTime) -> Option<civil::DateTime> {
    civil::DateTime::new(
        i16::try_from(at.year()).ok()?,
        u8::from(at.month()).cast_signed(),
        at.day().cast_signed(),
        at.hour().cast_signed(),
        at.minute().cast_signed(),
        0,
        0,
    )
    .ok()
}

/// `on` to the minute.
fn from_civil(on: civil::DateTime) -> Option<PrimitiveDateTime> {
    let month = Month::try_from(on.month().cast_unsigned()).ok()?;
    let day = Date::from_calendar_date(on.year().into(), month, on.day().cast_unsigned());
    let clock = Time::from_hms(on.hour().cast_unsigned(), on.minute().cast_unsigned(), 0);
    Some(PrimitiveDateTime::new(day.ok()?, clock.ok()?))
}

fn clock(at: Time) -> String {
    format!("{:02}:{:02}", at.hour(), at.minute())
}

/// `at` as it's written into the field: "8 January 2027 20:00".
pub(super) fn written(at: PrimitiveDateTime) -> String {
    let (day, month, year) = (at.day(), at.month(), at.year());
    format!("{day} {month} {year} {}", clock(at.time()))
}

/// "Fri 8 January 2027, 20:00".
pub(super) fn in_full(at: PrimitiveDateTime) -> String {
    let weekday = &at.weekday().to_string()[..3];
    let (day, month, year) = (at.day(), at.month(), at.year());
    format!("{weekday} {day} {month} {year}, {}", clock(at.time()))
}

#[cfg(test)]
mod tests {
    use time::macros::{datetime, time};

    use super::super::testing::an_event;
    use super::*;

    fn at(moment: &str) -> Timestamp {
        moment.parse().unwrap()
    }

    fn in_oslo() -> Starts {
        Starts::of_new(Some("Europe/Oslo"))
    }

    #[test]
    fn a_time_is_read_when_its_written_not_when_its_saved() {
        let mut starts = in_oslo();
        starts.read("20:00", at("2026-12-23T19:58:00+01:00"));
        let evening = datetime!(2026-12-23 20:00);
        assert_eq!(starts.at(at("2026-12-23T19:59:00+01:00")), Ok(evening));
        assert_eq!(
            starts.at(at("2026-12-23T20:01:00+01:00")),
            Err(WhenError::Past),
            "not tomorrow's"
        );
        assert_eq!(starts.last_read(), Some(evening));
        starts.read("tomorrow 20:00", at("2026-12-23T23:58:00+01:00"));
        assert_eq!(
            starts.at(at("2026-12-24T00:02:00+01:00")),
            Ok(datetime!(2026-12-24 20:00)),
            "a day after it was written"
        );
    }

    #[test]
    fn one_left_alone_stays_though_it_has_begun() {
        let mut event = an_event("Games", datetime!(2020-01-08 19:00 UTC));
        event.starts.zone = "Asia/Tokyo".into();
        let mut starts = Starts::of(&event, Some("Europe/Oslo"));
        let now = at("2026-12-23T12:00:00Z");
        assert_eq!(starts.at(now), Ok(start_of(&event)));
        starts.read("8 January 2020 19:00", now);
        assert_eq!(starts.at(now), Ok(start_of(&event)));
        starts.read("8 January 2020 18:00", now);
        assert_eq!(starts.at(now), Err(WhenError::Past));
        assert_eq!(starts.whose(), "Tokyo time, as it was made");
        assert_eq!(starts.to_send(start_of(&event)), event.starts);
    }

    #[test]
    fn whats_written_is_read_back_on_whose_clock_it_is() {
        let friday = datetime!(2027-01-08 20:00);
        assert_eq!(
            in_oslo().said(friday),
            "Fri 8 January 2027, 20:00, your time (Oslo)"
        );
        assert_eq!(
            Starts::of_new(None).said(friday),
            "Fri 8 January 2027, 20:00, UTC time, as this computer doesn’t say its time zone"
        );
        let now = at("2026-12-23T12:00:00Z");
        let mut starts = in_oslo();
        starts.read(&written(datetime!(2026-12-23 20:00)), now);
        assert_eq!(starts.at(now), Ok(datetime!(2026-12-23 20:00)));
        assert_eq!(starts.last_read().map(|at| at.time()), Some(time!(20:00)));
    }

    #[test]
    fn where_the_clocks_change_it_says_what_the_time_becomes() {
        assert_eq!(
            in_oslo().said(datetime!(2027-03-28 02:30)),
            "Sun 28 March 2027, 03:30, your time (Oslo). The clocks skip 02:30 that day."
        );
        assert_eq!(
            in_oslo().said(datetime!(2027-10-31 02:30)),
            "Sun 31 October 2027, 02:30, your time (Oslo). The clocks show 02:30 twice that \
             day: it’s the first."
        );
    }
}
