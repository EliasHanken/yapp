//! The workshop: what's on, what's warm and what's being printed. What's kept is only what
//! people did and when; how things are now follows from that and the time.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

/// What the printer makes, one after the other.
pub const PRINTS: [&str; 5] = [
    "Nose cone",
    "Fin, left",
    "Fin, right",
    "Camera mount",
    "Launch button",
];
/// How long one takes.
pub const PRINTING: Duration = Duration::seconds(90);
/// The heater does half a degree in this time.
const HALF_A_DEGREE: Duration = Duration::seconds(20);
/// How warm it can be, in tenths of a degree.
const COLDEST: i32 = 150;
const WARMEST: i32 = 240;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shop {
    pub printer: Printer,
    pub lamps_on: bool,
    pub work_light_on: bool,
    pub door: Door,
    pub heater: Heater,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Printer {
    /// How many were started.
    pub started: usize,
    /// How many of them people were told are done.
    #[serde(default)]
    told: usize,
    #[serde(with = "time::serde::timestamp::option")]
    pub began: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Door {
    pub open: bool,
    #[serde(with = "time::serde::timestamp::option")]
    pub since: Option<OffsetDateTime>,
}

/// Temperatures are in tenths of a degree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heater {
    pub wanted: i32,
    /// How warm it was when somebody last changed what they want.
    was: i32,
    #[serde(with = "time::serde::timestamp::option")]
    since: Option<OffsetDateTime>,
}

impl Default for Shop {
    fn default() -> Shop {
        Shop {
            printer: Printer::default(),
            lamps_on: true,
            work_light_on: false,
            door: Door {
                open: false,
                since: None,
            },
            heater: Heater {
                wanted: 190,
                was: 190,
                since: None,
            },
        }
    }
}

/// What the printer is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Printing {
    /// Nothing was printed yet.
    Idle,
    Busy {
        what: &'static str,
        gone: Duration,
    },
    Done {
        what: &'static str,
    },
}

impl Printer {
    pub fn now(&self, now: OffsetDateTime) -> Printing {
        let Some((began, last)) = self.began.zip(self.started.checked_sub(1)) else {
            return Printing::Idle;
        };
        let what = print(last);
        let gone = (now - began).max(Duration::ZERO);
        match gone < PRINTING {
            true => Printing::Busy { what, gone },
            false => Printing::Done { what },
        }
    }

    /// What comes next.
    pub fn next(&self) -> &'static str {
        print(self.started)
    }

    /// Start the next one; false while it's busy.
    pub fn start(&mut self, now: OffsetDateTime) -> bool {
        if matches!(self.now(now), Printing::Busy { .. }) {
            return false;
        }
        self.started += 1;
        self.began = Some(now);
        true
    }

    /// What's done and nobody was told of; now they are.
    pub fn tell(&mut self, now: OffsetDateTime) -> Option<&'static str> {
        match self.now(now) {
            Printing::Done { what } if self.told < self.started => {
                self.told = self.started;
                Some(what)
            }
            _ => None,
        }
    }

    /// When what it's printing is done, if it still is.
    pub fn done_at(&self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        match self.now(now) {
            Printing::Busy { .. } => self.began.map(|began| began + PRINTING),
            _ => None,
        }
    }
}

fn print(number: usize) -> &'static str {
    PRINTS[number % PRINTS.len()]
}

impl Door {
    pub fn set(&mut self, open: bool, now: OffsetDateTime) {
        if self.open != open {
            *self = Door {
                open,
                since: Some(now),
            };
        }
    }
}

impl Heater {
    /// How warm it is.
    pub fn now(&self, now: OffsetDateTime) -> i32 {
        let gone = self.since.map_or(Duration::ZERO, |since| now - since);
        let steps = (gone.whole_seconds() / HALF_A_DEGREE.whole_seconds()).max(0);
        let moved = i32::try_from(steps).unwrap_or(i32::MAX).saturating_mul(5);
        match self.wanted >= self.was {
            true => self.was.saturating_add(moved).min(self.wanted),
            false => self.was.saturating_sub(moved).max(self.wanted),
        }
    }

    /// Want it `by` tenths of a degree warmer.
    pub fn want(&mut self, by: i32, now: OffsetDateTime) {
        self.was = self.now(now);
        self.since = Some(now);
        self.wanted = (self.wanted + by).clamp(COLDEST, WARMEST);
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOON: OffsetDateTime = datetime!(2026-12-25 12:00 UTC);

    #[test]
    fn one_print_at_a_time_and_then_the_next() {
        let mut printer = Printer::default();
        assert_eq!(printer.now(NOON), Printing::Idle);
        assert!(printer.start(NOON));
        assert!(!printer.start(NOON + Duration::seconds(89)));
        assert_eq!(printer.done_at(NOON), Some(NOON + PRINTING));
        let done = NOON + PRINTING;
        assert_eq!(printer.now(done), Printing::Done { what: "Nose cone" });
        assert_eq!((printer.done_at(done), printer.next()), (None, "Fin, left"));
        for _ in 0..PRINTS.len() {
            printer.began = None;
            assert!(printer.start(done));
        }
        assert_eq!(printer.next(), "Fin, left");
    }

    #[test]
    fn a_print_is_told_once_however_late() {
        let mut printer = Printer::default();
        assert_eq!(printer.tell(NOON), None);
        printer.start(NOON);
        assert_eq!(printer.tell(NOON + Duration::seconds(89)), None);
        let morning = NOON + Duration::hours(20);
        assert_eq!(printer.tell(morning), Some("Nose cone"));
        assert_eq!(printer.tell(morning), None);
    }

    #[test]
    fn a_door_opened_twice_is_open() {
        let mut door = Shop::default().door;
        door.set(true, NOON);
        door.set(true, NOON + Duration::seconds(1));
        assert_eq!((door.open, door.since), (true, Some(NOON)));
    }

    #[test]
    fn it_gets_warm_slowly_and_no_warmer_than_wanted() {
        let mut heater = Shop::default().heater;
        heater.want(10, NOON);
        assert_eq!(heater.now(NOON), 190);
        assert_eq!(heater.now(NOON + Duration::seconds(20)), 195);
        assert_eq!(heater.now(NOON + Duration::hours(9)), 200);
        // Halfway up, somebody wants it cooler: it goes down from where it is.
        heater.want(-20, NOON + Duration::seconds(20));
        assert_eq!(heater.now(NOON + Duration::seconds(40)), 190);
        for _ in 0..50 {
            heater.want(10, NOON);
        }
        assert_eq!(heater.wanted, WARMEST);
    }
}
