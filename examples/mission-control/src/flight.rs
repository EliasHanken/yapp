//! One flight: who says Go, the count, and where the rocket is. No input, no output and no
//! clock of its own: whoever uses it says how late it is.

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::{RowIcon, UserId};

/// The stations: a name of your own, what people read, and a picture.
pub const STATIONS: [(&str, &str, RowIcon); 4] = [
    ("engines", "Engines", RowIcon::Tool),
    ("guidance", "Guidance", RowIcon::Computer),
    ("weather", "Weather", RowIcon::Place),
    ("parachute", "Parachute", RowIcon::Home),
];

/// How long the count is.
pub const COUNT: Duration = Duration::from_secs(8);
/// When the first stage falls away and when the second is empty, after liftoff.
pub const FIRST_STAGE: u64 = 12;
pub const SECOND_STAGE: u64 = 24;
/// From here on the engine runs too hot, and here it gives up.
const HOT: u64 = 9;
const TOO_HOT: u64 = 18;

/// Where the rocket is: seconds after liftoff, metres up, metres a second. In between it's
/// a straight line.
type Course = [(u64, u64, u64)];

const WELL: &Course = &[
    (0, 0, 0),
    (12, 4_200, 620),
    (24, 16_000, 1_150),
    (32, 21_300, 0),
    (36, 18_500, 340),
    (48, 0, 5),
];
/// The same until the engine gives up.
const CUT_SHORT: &Course = &[
    (0, 0, 0),
    (12, 4_200, 620),
    (18, 9_800, 880),
    (24, 12_400, 0),
    (28, 10_600, 310),
    (42, 0, 6),
];
/// As high as it gets.
pub const TOP: u64 = 21_300;

/// Whoever took a station, and what they say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Station {
    pub who: UserId,
    pub go: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The crew says Go or No-go.
    Asking,
    Counting {
        since: OffsetDateTime,
    },
    Flying {
        since: OffsetDateTime,
        /// Somebody throttled down in time.
        cooled: bool,
    },
    Landed(Landing),
}

/// How it went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Landing {
    pub height: u64,
    pub seconds: u64,
    /// The engine gave up on the way.
    pub cut_short: bool,
}

/// What the instruments say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub seconds: u64,
    pub height: u64,
    pub speed: u64,
    pub falling: bool,
    /// Of each stage, in hundredths; `None` once it fell away.
    pub first_stage: Option<u64>,
    pub second_stage: u64,
    /// It runs too hot, and somebody should throttle down.
    pub hot: bool,
    /// Nobody did, and the engine is off for good.
    pub gave_up: bool,
}

/// Why a press did nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum No {
    /// Another has the station.
    Taken(UserId),
    /// Not every station says Go.
    NotAllGo,
    /// Too late or too early for that.
    NotNow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flight {
    stations: [Option<Station>; STATIONS.len()],
    phase: Phase,
}

impl Default for Flight {
    fn default() -> Flight {
        Flight {
            stations: [None; STATIONS.len()],
            phase: Phase::Asking,
        }
    }
}

impl Flight {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// When it lifts off or did, while it's under way.
    pub fn liftoff(&self) -> Option<OffsetDateTime> {
        match self.phase {
            Phase::Counting { since } => Some(since + COUNT),
            Phase::Flying { since, .. } => Some(since),
            Phase::Asking | Phase::Landed(_) => None,
        }
    }

    /// Each station's id, name and picture, and who has it.
    pub fn stations(
        &self,
    ) -> impl Iterator<Item = (&'static str, &'static str, RowIcon, Option<Station>)> + '_ {
        let all = STATIONS.iter().zip(&self.stations);
        all.map(|((id, name, icon), who)| (*id, *name, *icon, *who))
    }

    /// How many stations say Go.
    pub fn gos(&self) -> usize {
        self.stations.iter().flatten().filter(|s| s.go).count()
    }

    pub fn all_go(&self) -> bool {
        self.gos() == STATIONS.len()
    }

    /// `who` says Go or No-go for `station`, and has it from then on.
    pub fn say(&mut self, station: &str, who: UserId, go: bool) -> Result<(), No> {
        let place = STATIONS.iter().position(|(id, ..)| *id == station);
        let place = place.ok_or(No::NotNow)?;
        if self.phase != Phase::Asking {
            return Err(No::NotNow);
        }
        if let Some(taken) = self.stations[place].filter(|taken| taken.who != who) {
            return Err(No::Taken(taken.who));
        }
        self.stations[place] = Some(Station { who, go });
        Ok(())
    }

    /// Start the count. Like all of these it's fine if it is so already: people press twice.
    pub fn start(&mut self, now: OffsetDateTime) -> Result<(), No> {
        match self.phase {
            Phase::Counting { .. } => Ok(()),
            Phase::Asking if self.all_go() => {
                self.phase = Phase::Counting { since: now };
                Ok(())
            }
            Phase::Asking => Err(No::NotAllGo),
            _ => Err(No::NotNow),
        }
    }

    /// Stop the count. Everyone says Go again.
    pub fn hold(&mut self) -> Result<(), No> {
        match self.phase {
            Phase::Counting { .. } => {
                self.phase = Phase::Asking;
                for station in self.stations.iter_mut().flatten() {
                    station.go = false;
                }
                Ok(())
            }
            Phase::Asking => Ok(()),
            _ => Err(No::NotNow),
        }
    }

    pub fn throttle_down(&mut self, now: OffsetDateTime) -> Result<(), No> {
        match (self.reading(now), &mut self.phase) {
            (_, Phase::Flying { cooled: true, .. }) => Ok(()),
            (Some(reading), Phase::Flying { cooled, .. }) if reading.hot => {
                *cooled = true;
                Ok(())
            }
            _ => Err(No::NotNow),
        }
    }

    /// Everybody off their station, before it's under way.
    pub fn clear(&mut self) -> Result<(), No> {
        match self.phase {
            Phase::Asking => {
                *self = Flight::default();
                Ok(())
            }
            _ => Err(No::NotNow),
        }
    }

    /// After a landing, the next one. Whoever took a station for it since keeps that.
    pub fn next_flight(&mut self) -> Result<(), No> {
        match self.phase {
            Phase::Landed(_) => {
                *self = Flight::default();
                Ok(())
            }
            Phase::Asking => Ok(()),
            _ => Err(No::NotNow),
        }
    }

    /// Let the time pass: the count ends in liftoff, a flight in a landing.
    pub fn go_on(&mut self, now: OffsetDateTime) {
        match self.phase {
            Phase::Counting { since } if now >= since + COUNT => {
                let since = since + COUNT;
                self.phase = Phase::Flying {
                    since,
                    cooled: false,
                };
            }
            Phase::Flying { since, cooled } => {
                let cut_short = !cooled;
                let (seconds, ..) = end(course(cut_short));
                if now >= since + Duration::from_secs(seconds) {
                    self.phase = Phase::Landed(Landing {
                        height: highest(course(cut_short)),
                        seconds,
                        cut_short,
                    });
                }
            }
            _ => {}
        }
    }

    pub fn reading(&self, now: OffsetDateTime) -> Option<Reading> {
        let Phase::Flying { since, cooled } = self.phase else {
            return None;
        };
        let course = course(!cooled);
        let (last, ..) = end(course);
        let seconds = between(since, now).as_secs().min(last);
        let (height, speed) = at(course, seconds);
        let gave_up = !cooled && seconds >= TOO_HOT;
        // What's in the tank then stays there.
        let burning = if gave_up { TOO_HOT } else { seconds };
        let burnt = |from: u64, to: u64| 100 - (burning.clamp(from, to) - from) * 100 / (to - from);
        Some(Reading {
            seconds,
            height,
            speed,
            falling: at(course, seconds + 1).0 < height,
            first_stage: (seconds < FIRST_STAGE).then(|| burnt(0, FIRST_STAGE)),
            second_stage: burnt(FIRST_STAGE, SECOND_STAGE),
            hot: !cooled && (HOT..TOO_HOT).contains(&seconds),
            gave_up,
        })
    }

    /// How long this page stays true; `None` until somebody presses something. A bot's panels
    /// get 18 new pages a minute, so what's most exciting gets most of them.
    pub fn next_page(&self, now: OffsetDateTime) -> Option<Duration> {
        match (self.phase, self.reading(now)) {
            // The apps count down by themselves.
            (Phase::Counting { since }, _) => Some(between(now, since + COUNT)),
            (_, Some(reading)) if reading.seconds >= SECOND_STAGE => Some(Duration::from_secs(5)),
            (_, Some(_)) => Some(Duration::from_secs(3)),
            (_, None) => None,
        }
    }
}

/// How long it is from one moment to a later one.
fn between(from: OffsetDateTime, to: OffsetDateTime) -> Duration {
    (to - from).try_into().unwrap_or_default()
}

fn course(cut_short: bool) -> &'static Course {
    if cut_short { CUT_SHORT } else { WELL }
}

fn end(course: &Course) -> (u64, u64, u64) {
    course.last().copied().unwrap_or_default()
}

fn highest(course: &Course) -> u64 {
    course.iter().map(|(_, up, _)| *up).max().unwrap_or(0)
}

/// Height and speed after `seconds`.
fn at(course: &Course, seconds: u64) -> (u64, u64) {
    let leg = course.windows(2).find(|leg| seconds <= leg[1].0);
    let Some([from, to]) = leg else {
        let (_, height, speed) = end(course);
        return (height, speed);
    };
    let on_the_way = |a: u64, b: u64| {
        let (gone, all) = (seconds - from.0, to.0 - from.0);
        (a * (all - gone) + b * gone) / all
    };
    (on_the_way(from.1, to.1), on_the_way(from.2, to.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: OffsetDateTime, seconds: u64) -> OffsetDateTime {
        start + Duration::from_secs(seconds)
    }

    /// A flight whose count began at `start`.
    fn counting(start: OffsetDateTime) -> Flight {
        let mut flight = Flight::default();
        let who = UserId::new();
        for (station, ..) in STATIONS {
            assert_eq!(flight.say(station, who, true), Ok(()));
        }
        assert_eq!(flight.start(start), Ok(()));
        flight
    }

    #[test]
    fn only_whoever_has_a_station_speaks_for_it() {
        let (ada, ben) = (UserId::new(), UserId::new());
        let mut flight = Flight::default();
        assert_eq!(flight.say("engines", ada, true), Ok(()));
        assert_eq!(flight.say("engines", ben, false), Err(No::Taken(ada)));
        // Pressed twice it's still Go.
        assert_eq!(flight.say("engines", ada, true), Ok(()));
        assert_eq!(flight.gos(), 1);
        assert_eq!(flight.say("engines", ada, false), Ok(()));
        assert_eq!(flight.say("kitchen", ada, true), Err(No::NotNow));
        assert_eq!(flight.gos(), 0);
    }

    #[test]
    fn it_counts_only_when_everyone_says_go() {
        let now = OffsetDateTime::now_utc();
        let mut flight = Flight::default();
        for (station, ..) in STATIONS {
            assert_eq!(flight.start(now), Err(No::NotAllGo));
            flight.say(station, UserId::new(), true).unwrap();
        }
        assert_eq!(flight.start(now), Ok(()));
        assert_eq!(flight.start(after(now, 1)), Ok(()));
        // Not once in between: it's one page until then.
        let left = flight.next_page(after(now, 2));
        assert_eq!(left, Some(Duration::from_secs(6)));
        // Whoever holds the count wants to hear everyone again.
        assert_eq!(flight.hold(), Ok(()));
        assert_eq!((flight.gos(), flight.phase()), (0, Phase::Asking));
    }

    #[test]
    fn throttled_down_in_time_it_gets_all_the_way_up() {
        let start = OffsetDateTime::now_utc();
        let mut flight = counting(start);
        let up = after(start, COUNT.as_secs());
        flight.go_on(up);
        assert_eq!(flight.throttle_down(after(up, 3)), Err(No::NotNow));
        assert!(flight.reading(after(up, 10)).unwrap().hot);
        assert_eq!(flight.throttle_down(after(up, 10)), Ok(()));
        assert_eq!(flight.throttle_down(after(up, 11)), Ok(()));
        let reading = flight.reading(after(up, 13)).unwrap();
        assert_eq!((reading.hot, reading.first_stage), (false, None));
        assert!(reading.second_stage < 100 && !reading.falling);
        assert!(flight.reading(after(up, 40)).unwrap().falling);
        flight.go_on(after(up, 47));
        assert!(matches!(flight.phase(), Phase::Flying { .. }));
        flight.go_on(after(up, 48));
        let landing = Landing {
            height: TOP,
            seconds: 48,
            cut_short: false,
        };
        assert_eq!(flight.phase(), Phase::Landed(landing));
        assert_eq!(flight.next_flight(), Ok(()));
        assert_eq!(flight, Flight::default());
        // Pressed twice, it doesn't take the station from whoever was quick.
        flight.say("engines", UserId::new(), true).unwrap();
        assert_eq!((flight.next_flight(), flight.gos()), (Ok(()), 1));
        assert_eq!((flight.clear(), flight.gos()), (Ok(()), 0));
    }

    #[test]
    fn nobody_at_the_throttle_and_it_comes_down_early() {
        let start = OffsetDateTime::now_utc();
        let mut flight = counting(start);
        let up = after(start, COUNT.as_secs());
        flight.go_on(up);
        assert!(!flight.reading(after(up, 17)).unwrap().gave_up);
        // From then on, also while it still climbs a little.
        let (climbing, falling) = (after(up, 21), after(up, 30));
        let climbing = flight.reading(climbing).unwrap();
        assert!(climbing.gave_up && !climbing.falling && climbing.second_stage > 0);
        let falling = flight.reading(falling).unwrap();
        assert!(falling.gave_up && falling.falling);
        assert_eq!(flight.throttle_down(after(up, 18)), Err(No::NotNow));
        assert_eq!(flight.clear(), Err(No::NotNow));
        flight.go_on(after(up, 60));
        let Phase::Landed(landing) = flight.phase() else {
            panic!("{:?}", flight.phase());
        };
        assert!(landing.cut_short && landing.height < TOP);
    }

    #[test]
    fn a_flight_fits_in_a_minutes_pages() {
        let start = OffsetDateTime::now_utc();
        for throttled in [true, false] {
            let mut flight = counting(start);
            let mut now = start;
            let mut pages = 1;
            while let Some(wait) = flight.next_page(now) {
                now += wait;
                flight.go_on(now);
                if throttled {
                    let _ = flight.throttle_down(now);
                }
                pages += 1;
            }
            assert!(pages <= 18, "{pages} pages in {:?}", now - start);
        }
    }
}
