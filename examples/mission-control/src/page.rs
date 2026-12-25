//! What the panel shows.

use time::OffsetDateTime;
use yapp_bot::types::RowTone;
use yapp_bot::{PanelPage, Row};

use crate::Log;
use crate::flight::{COUNT, Flight, Landing, Phase, Reading, STATIONS, TOP};

/// What the buttons are called ([`yapp_bot::Bot::button`]).
pub const GO: &str = "go";
pub const NO_GO: &str = "no-go";
pub const START: &str = "start";
pub const HOLD: &str = "hold";
pub const THROTTLE: &str = "throttle";
pub const CLEAR: &str = "clear";
pub const NEXT: &str = "next";

/// Faster than it ever goes, so the bar is never quite full.
const FAST: u64 = 1_200;

/// The page for `flight`, with the flights so far.
pub fn page(flight: &Flight, log: &Log, now: OffsetDateTime) -> PanelPage {
    let number = match flight.phase() {
        // It's in the log already.
        Phase::Landed(_) => log.flown,
        _ => log.next(),
    };
    let page = PanelPage::new().heading(format!("Flight {number}"));
    let page = match (flight.phase(), flight.reading(now)) {
        (Phase::Counting { since }, _) => counting(page, flight, since),
        (_, Some(reading)) => flying(page, reading),
        (Phase::Landed(landing), _) => landed(page, landing),
        _ => asking(page, flight),
    };
    so_far(page, log)
}

fn asking(page: PanelPage, flight: &Flight) -> PanelPage {
    let page = match (flight.gos(), flight.all_go()) {
        (_, true) => page.text("Everyone says Go. Start the count when you dare."),
        (0, _) => page.text("Take a station and say Go. One person can have several."),
        (gos, _) => page.text(format!("{gos} of {} say Go.", STATIONS.len())),
    };
    let page = page.rows(crew(flight, true));
    match flight.all_go() {
        true => page
            .primary(START, "Start the count")
            .button(CLEAR, "Everyone off"),
        false if flight.stations().any(|(.., who)| who.is_some()) => {
            page.button(CLEAR, "Everyone off")
        }
        false => page,
    }
}

/// A row for each station, with its button if they may still speak.
fn crew(flight: &Flight, asking: bool) -> impl Iterator<Item = Row> + '_ {
    flight.stations().map(move |(id, name, icon, taken)| {
        let row = Row::new(id).title(name);
        let (row, label) = match taken {
            None => (row.icon(icon).value("Nobody yet").tone(RowTone::Off), "Go"),
            Some(s) if s.go => (row.person(s.who).value("Go").tone(RowTone::Good), "No-go"),
            Some(s) => (row.person(s.who).value("No-go").tone(RowTone::Bad), "Go"),
        };
        match (asking, label) {
            (false, _) => row,
            (true, "Go") => row.primary(GO, label),
            (true, _) => row.button(NO_GO, label),
        }
    })
}

/// One page for the whole count: the apps move the bar and say how long it is.
fn counting(page: PanelPage, flight: &Flight, since: OffsetDateTime) -> PanelPage {
    let count = Row::new("count").title("Liftoff");
    page.row(count.tone(RowTone::Busy).runs(since, since + COUNT))
        .danger(HOLD, "Hold the count")
        .rows(crew(flight, false))
}

fn flying(page: PanelPage, r: Reading) -> PanelPage {
    let (what, tone) = match r {
        Reading { gave_up: true, .. } => ("The engine gave up", RowTone::Warning),
        Reading { falling: true, .. } => ("Coming down", RowTone::Busy),
        Reading { hot: true, .. } => ("The engine runs hot", RowTone::Warning),
        _ => ("Climbing", RowTone::Good),
    };
    let row = Row::new("now")
        .title(what)
        .tone(tone)
        .value(format!("{} s", r.seconds));
    let row = match r {
        Reading { hot: true, .. } => row
            .note("It gives up in a few seconds")
            .primary(THROTTLE, "Throttle down"),
        Reading { gave_up: true, .. } if r.falling => row.note("Coming down early"),
        Reading { gave_up: true, .. } => row.note("It climbs a little further by itself"),
        _ => row,
    };
    let first = Row::new("first").title("First stage");
    let first = match r.first_stage {
        Some(fuel) => fuel_left(first, fuel),
        None => first.value("Fell away").tone(RowTone::Off),
    };
    let second = Row::new("second").title("Second stage");
    let second = match (r.second_stage, r.falling) {
        (_, true) => second.value("Fell away").tone(RowTone::Off),
        (fuel, _) => fuel_left(second, fuel),
    };
    let parachute = Row::new("parachute").title("Parachute");
    let parachute = match r.falling {
        true => parachute.value("Open").tone(RowTone::Good),
        false => parachute.value("Packed").tone(RowTone::Off),
    };
    page.rows([
        row,
        Row::new("height")
            .title("Height")
            .value(kilometres(r.height))
            .bar(r.height, TOP),
        Row::new("speed")
            .title("Speed")
            .value(format!("{} m/s", r.speed))
            .bar(r.speed, FAST),
        first,
        second,
        parachute,
    ])
}

fn fuel_left(row: Row, fuel: u64) -> Row {
    row.value(format!("{fuel} % fuel")).bar(fuel, 100)
}

fn landed(page: PanelPage, landing: Landing) -> PanelPage {
    page.text(outcome(landing)).primary(NEXT, "Next flight")
}

/// How it went, in a sentence.
pub fn outcome(landing: Landing) -> String {
    let up = kilometres(landing.height);
    match landing.cut_short {
        false => format!(
            "It went up {up} and landed softly after {} seconds.",
            landing.seconds
        ),
        true => format!(
            "The engine got too hot and gave up. It still went up {up}, and the parachute held."
        ),
    }
}

fn so_far(page: PanelPage, log: &Log) -> PanelPage {
    if log.flights.is_empty() {
        return page;
    }
    let best = log.flights.iter().map(|f| f.height).max().unwrap_or(0);
    let flights = log.flights.iter().rev().map(|flight| {
        Row::new(format!("flight-{}", flight.number))
            .lead(flight.number.to_string())
            .title(match flight.cut_short {
                true => "Came down early",
                false => "All the way up",
            })
            .value(kilometres(flight.height))
            .bar(flight.height, best)
    });
    page.heading("Flights so far").rows(flights)
}

fn kilometres(metres: u64) -> String {
    format!("{}.{} km", metres / 1_000, metres % 1_000 / 100)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use yapp_bot::types::UserId;

    use super::*;

    fn is_fine(page: &PanelPage) {
        assert_eq!(page.problems(), []);
    }

    #[test]
    fn every_page_of_a_flight_is_one_yapp_takes() {
        let mut log = Log::default();
        let now = OffsetDateTime::now_utc();
        let mut flight = Flight::default();
        is_fine(&page(&flight, &log, now));
        for (station, ..) in STATIONS {
            flight.say(station, UserId::new(), true).unwrap();
            is_fine(&page(&flight, &log, now));
        }
        flight.start(now).unwrap();
        for second in 0..60 {
            let now = now + Duration::from_secs(second);
            flight.go_on(now);
            is_fine(&page(&flight, &log, now));
        }
        // As long a log and as high a number as there'll be.
        for _ in 0..9_999 {
            log.add(Landing {
                height: TOP,
                seconds: 48,
                cut_short: false,
            });
        }
        is_fine(&page(&flight, &log, now));
    }

    /// It's the same page however late it is, so it's sent once.
    #[test]
    fn the_count_is_one_page() {
        let start = OffsetDateTime::now_utc();
        let mut flight = Flight::default();
        for (station, ..) in STATIONS {
            flight.say(station, UserId::new(), true).unwrap();
        }
        flight.start(start).unwrap();
        let at = |seconds| {
            page(
                &flight,
                &Log::default(),
                start + Duration::from_secs(seconds),
            )
        };
        assert_eq!(at(0), at(7));
        assert!(format!("{:?}", at(0)).contains("Runs"));
    }

    #[test]
    fn an_engine_that_gave_up_isnt_climbing() {
        let start = OffsetDateTime::now_utc();
        let mut flight = Flight::default();
        for (station, ..) in STATIONS {
            flight.say(station, UserId::new(), true).unwrap();
        }
        flight.start(start).unwrap();
        let liftoff = start + COUNT;
        flight.go_on(liftoff);
        let says = |seconds, what: &str| {
            let now = liftoff + Duration::from_secs(seconds);
            format!("{:?}", page(&flight, &Log::default(), now)).contains(what)
        };
        assert!(says(5, "Climbing") && says(17, "runs hot"));
        for seconds in [18, 21, 30, 41] {
            assert!(says(seconds, "gave up"), "{seconds}");
            assert!(!says(seconds, "Climbing"), "{seconds}");
        }
    }

    #[test]
    fn heights_are_read_in_kilometres() {
        assert_eq!(kilometres(0), "0.0 km");
        assert_eq!(kilometres(4_260), "4.2 km");
        assert_eq!(kilometres(21_300), "21.3 km");
    }
}
