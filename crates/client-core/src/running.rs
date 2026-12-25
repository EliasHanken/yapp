//! What a row that runs by itself shows at a moment
//! ([`PanelRow::runs`](yapp_protocol::panels::PanelRow::runs)): how full its bar is, the time
//! left, and when either is another. Pure, so every app says the same.

use std::time::Duration;

use time::OffsetDateTime;
use yapp_protocol::panels::Runs;

/// After the end. Whether it's done only the bot knows.
const OVER: &str = "any moment now";

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// Under this much left the seconds are counted.
const COUNTED: i64 = 10 * MINUTE;
/// So many different lengths a longer bar has.
const STEPS: i32 = 500;
/// The longest it stands still: what's left is told in minutes then.
const LONGEST: f64 = 10.0;
/// The shortest, however near the next second is.
const SHORTEST: f64 = 0.02;

/// Something that runs, at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    /// How much of its time is over, from 0 to 1.
    pub share: f32,
    /// "2 h 14 min", "5:48", "in 3:00" before it begins, "any moment now" after the end.
    pub left: String,
    /// The same for a screen reader: "5 minutes and 48 seconds left".
    pub said: String,
    /// How long until this looks different; `None` once it's over.
    pub next: Option<Duration>,
}

impl Running {
    pub fn at(now: OffsetDateTime, runs: &Runs) -> Self {
        let left = (runs.until - now).as_seconds_f64();
        let to_begin = (runs.from - now).as_seconds_f64();
        let all = (runs.until - runs.from).as_seconds_f64();
        if left <= 0.0 {
            return Running {
                share: 1.0,
                left: OVER.to_owned(),
                said: OVER.to_owned(),
                next: None,
            };
        }
        if to_begin > 0.0 {
            return Running {
                share: 0.0,
                left: format!("in {}", short(to_begin)),
                said: format!("starts in {}", long(to_begin)),
                next: Some(stands_still(to_begin, to_begin)),
            };
        }
        Running {
            share: (1.0 - left / all).clamp(0.0, 1.0) as f32,
            left: short(left),
            said: format!("{} left", long(left)),
            next: Some(stands_still(left, all)),
        }
    }

    pub fn is_over(&self) -> bool {
        self.next.is_none()
    }
}

/// How long nothing about something `all` seconds long looks different with `left` to go:
/// until the next whole second while they're counted, else a little longer.
fn stands_still(left: f64, all: f64) -> Duration {
    let counted = COUNTED as f64;
    let wait = match left <= counted {
        true => left.ceil() - 1.0,
        false => {
            let step = (all / f64::from(STEPS)).clamp(1.0, LONGEST);
            (left - step).max(counted)
        }
    };
    Duration::from_secs_f64((left - wait).max(SHORTEST))
}

/// Whole seconds: the last one counts until it's over.
fn whole(seconds: f64) -> i64 {
    seconds.ceil() as i64
}

fn short(seconds: f64) -> String {
    let s = whole(seconds);
    match s {
        s if s >= DAY => format!("{} d {} h", s / DAY, s % DAY / HOUR),
        s if s >= HOUR => format!("{} h {} min", s / HOUR, s % HOUR / MINUTE),
        s if s >= COUNTED => format!("{} min", s / MINUTE),
        s => format!("{}:{:02}", s / MINUTE, s % MINUTE),
    }
}

fn long(seconds: f64) -> String {
    let s = whole(seconds);
    let (first, second) = match s {
        s if s >= DAY => ((s / DAY, "day"), (s % DAY / HOUR, "hour")),
        s if s >= HOUR => ((s / HOUR, "hour"), (s % HOUR / MINUTE, "minute")),
        s if s >= COUNTED => ((s / MINUTE, "minute"), (0, "second")),
        s => ((s / MINUTE, "minute"), (s % MINUTE, "second")),
    };
    let parts: Vec<String> = [first, second]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, unit)| format!("{n} {unit}{}", if n == 1 { "" } else { "s" }))
        .collect();
    parts.join(" and ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const FROM: OffsetDateTime = datetime!(2026-12-24 18:00 UTC);

    fn runs(seconds: i64) -> Runs {
        Runs {
            from: FROM,
            until: FROM + time::Duration::seconds(seconds),
        }
    }

    /// Something `all` seconds long with `left` to go.
    fn with_left(all: i64, left: f64) -> Running {
        let runs = runs(all);
        Running::at(runs.until - time::Duration::seconds_f64(left), &runs)
    }

    #[test]
    fn the_time_left_is_told_as_exactly_as_it_matters() {
        for (left, short, said) in [
            (100_800.0, "1 d 4 h", "1 day and 4 hours left"),
            (8_040.0, "2 h 14 min", "2 hours and 14 minutes left"),
            (3_600.0, "1 h 0 min", "1 hour left"),
            (839.0, "13 min", "13 minutes left"),
            (600.0, "10 min", "10 minutes left"),
            (348.0, "5:48", "5 minutes and 48 seconds left"),
            (61.0, "1:01", "1 minute and 1 second left"),
            (7.4, "0:08", "8 seconds left"),
            (0.1, "0:01", "1 second left"),
        ] {
            let now = with_left(200_000, left);
            assert_eq!((&*now.left, &*now.said), (short, said), "{left}");
        }
    }

    /// Whoever runs it says what came of it.
    #[test]
    fn after_the_end_its_any_moment_and_never_done() {
        for past in [0.0, -1.0, -90_000.0] {
            let now = with_left(60, past);
            assert_eq!((&*now.left, now.share), ("any moment now", 1.0));
            assert!(now.is_over() && now.said == now.left);
        }
    }

    #[test]
    fn before_it_begins_the_bar_is_empty() {
        let now = Running::at(FROM - time::Duration::minutes(3), &runs(60));
        assert_eq!((&*now.left, now.share), ("in 3:00", 0.0));
        assert_eq!(now.said, "starts in 3 minutes");
        assert_eq!(now.next, Some(Duration::from_secs(1)));
    }

    #[test]
    fn the_bar_is_as_full_as_time_is_over() {
        assert_eq!(with_left(200, 200.0).share, 0.0);
        assert_eq!(with_left(200, 50.0).share, 0.75);
    }

    /// Each second while they're counted, right as one is over; a long one less often.
    #[test]
    fn it_looks_different_at_most_once_a_second() {
        let next = |all, left| with_left(all, left).next.unwrap().as_secs_f64();
        let near = |a: f64, b: f64| assert!((a - b).abs() < 0.001, "{a} isn't {b}");
        near(next(480, 7.4), 0.4);
        near(next(480, 7.0), 1.0);
        near(next(480, 7.001), 0.02);
        near(next(1_000, 700.0), 2.0);
        near(next(200_000, 100_000.0), 10.0);
        near(next(200_000, 603.0), 3.0);
        // Followed to the end, no count is left out.
        let (mut left, mut said) = (12.3, Vec::new());
        while left > 0.0 {
            let now = with_left(480, left);
            said.push(now.left);
            left -= now.next.unwrap().as_secs_f64();
        }
        let all: Vec<String> = (1..=13).rev().map(|s| format!("0:{s:02}")).collect();
        assert_eq!(said, all);
    }
}
