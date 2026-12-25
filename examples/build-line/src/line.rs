//! The build line: one commit is tested after another until one fails, and then it waits for
//! somebody to fix it. What's kept is what people did and when; the rest follows from the time.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use yapp_bot::types::UserId;

/// The commits, one after the other and then from the start.
pub const COMMITS: [&str; 10] = [
    "Read the height in its own task",
    "Clamp the steering",
    "Open the parachute only when falling",
    "Count down in whole seconds",
    "Less glue in the manual",
    "Save the flight when it lands",
    "Warn before the engine gets hot",
    "Say which station said No-go",
    "Draw the course while it flies",
    "Bigger buttons for cold fingers",
];
/// How many tests a commit has to pass.
pub const TESTS: i64 = 60;
/// How long that takes.
const TESTING: Duration = Duration::seconds(45);
/// Until the next commit, if nobody pushes one.
const NEXT: Duration = Duration::seconds(90);
/// How long a fix takes.
const FIXING: Duration = Duration::seconds(40);
/// Of so many commits, one fails.
const ONE_FAILS_OF: u32 = 4;
/// So much stays on the page.
const MOST_READY: usize = 12;
const MOST_SHIPPED: usize = 3;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Line {
    /// The commit that's being tested, or comes next, counting from 0.
    number: u32,
    /// When its tests begin; `None` before the first press.
    #[serde(with = "time::serde::timestamp::option")]
    begins: Option<OffsetDateTime>,
    red: Option<Red>,
    /// Those that passed since the last version, the oldest first.
    pub ready: Vec<u32>,
    /// The last versions, the newest first.
    pub shipped: Vec<Shipped>,
}

/// A commit that failed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Red {
    who: Option<UserId>,
    #[serde(with = "time::serde::timestamp::option")]
    since: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shipped {
    pub version: u32,
    pub commits: Vec<u32>,
    pub who: UserId,
    #[serde(with = "time::serde::timestamp")]
    pub at: OffsetDateTime,
}

/// What the line is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Now {
    Waiting,
    Testing { commit: u32, passed: i64 },
    Red { commit: u32, who: Option<UserId> },
}

/// The words of a commit.
pub fn words(commit: u32) -> &'static str {
    COMMITS[commit as usize % COMMITS.len()]
}

/// The test at which it fails, if it does.
pub fn fails_at(commit: u32) -> Option<i64> {
    let fails = commit % ONE_FAILS_OF == ONE_FAILS_OF - 1;
    fails.then(|| 20 + i64::from(commit) * 7 % 35)
}

impl Line {
    /// How it is at `now`. Do this before anything else: it takes the line there.
    pub fn go_on(&mut self, now: OffsetDateTime) -> Now {
        loop {
            // Always ends: sooner or later a commit fails, and that waits for a person.
            match &self.red {
                Some(red) => match red.since.map(|since| since + FIXING) {
                    Some(fixed) if now >= fixed => self.passes(fixed),
                    _ => {
                        return Now::Red {
                            commit: self.number,
                            who: red.who,
                        };
                    }
                },
                None => {
                    let Some(begins) = self.begins.filter(|begins| now >= *begins) else {
                        return Now::Waiting;
                    };
                    let gone = (now - begins).whole_seconds();
                    let passed = (gone * TESTS / TESTING.whole_seconds()).min(TESTS);
                    match fails_at(self.number) {
                        Some(test) if passed >= test => self.red = Some(Red::default()),
                        _ if passed == TESTS => self.passes(begins + TESTING),
                        _ => {
                            return Now::Testing {
                                commit: self.number,
                                passed,
                            };
                        }
                    }
                }
            }
        }
    }

    fn passes(&mut self, at: OffsetDateTime) {
        self.red = None;
        self.ready.push(self.number);
        let old = self.ready.len().saturating_sub(MOST_READY);
        self.ready.drain(..old);
        self.number += 1;
        self.begins = Some(at + NEXT);
    }

    /// Test the next commit now, if none is being tested; false if one is red.
    pub fn push(&mut self, now: OffsetDateTime) -> bool {
        match self.go_on(now) {
            Now::Waiting => self.begins = Some(now),
            Now::Testing { .. } => {}
            Now::Red { .. } => return false,
        }
        true
    }

    /// `who` fixes the red one; false if somebody else does, or nothing is red.
    pub fn take(&mut self, who: UserId, now: OffsetDateTime) -> bool {
        self.go_on(now);
        match &mut self.red {
            Some(red) if red.who.is_none() => {
                (red.who, red.since) = (Some(who), Some(now));
                true
            }
            Some(red) => red.who == Some(who),
            _ => false,
        }
    }

    /// Make a version of what's ready; `None` if nothing is, or something is red.
    pub fn ship(&mut self, who: UserId, now: OffsetDateTime) -> Option<&Shipped> {
        self.go_on(now);
        if !self.may_ship() {
            return None;
        }
        let shipped = Shipped {
            version: self.version() + 1,
            commits: std::mem::take(&mut self.ready),
            who,
            at: now,
        };
        self.shipped.insert(0, shipped);
        self.shipped.truncate(MOST_SHIPPED);
        self.shipped.first()
    }

    pub fn may_ship(&self) -> bool {
        self.red.is_none() && !self.ready.is_empty()
    }

    /// The version that's out: 0 before the first.
    pub fn version(&self) -> u32 {
        self.shipped.first().map_or(0, |last| last.version)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOON: OffsetDateTime = datetime!(2026-12-25 12:00 UTC);

    fn after(seconds: i64) -> OffsetDateTime {
        NOON + Duration::seconds(seconds)
    }

    #[test]
    fn it_goes_on_by_itself_until_one_is_red() {
        let mut line = Line::default();
        assert_eq!(line.go_on(NOON), Now::Waiting);
        assert!(line.push(NOON) && line.push(after(1)));
        let testing = Now::Testing {
            commit: 0,
            passed: 40,
        };
        assert_eq!(line.go_on(after(30)), testing);
        assert_eq!(line.go_on(after(45)), Now::Waiting);
        // A night later it's where it stopped, and not a thousand builds on.
        let red = |who| Now::Red { commit: 3, who };
        assert_eq!(line.go_on(after(36_000)), red(None));
        assert_eq!(line.ready, [0, 1, 2]);

        let ada = UserId::new();
        assert!(!line.may_ship() && line.ship(ada, after(36_000)).is_none());
        assert!(line.take(ada, after(36_000)));
        assert!(!line.take(UserId::new(), after(36_001)));
        // Pressed twice, it takes no longer.
        assert!(line.take(ada, after(36_002)) && !line.push(after(36_002)));
        assert_eq!(line.go_on(after(36_039)), red(Some(ada)));
        assert_eq!(line.go_on(after(36_040)), Now::Waiting);
        assert_eq!(line.ready, [0, 1, 2, 3]);
    }

    #[test]
    fn a_version_takes_what_is_ready() {
        let who = UserId::new();
        let mut line = Line::default();
        assert!(line.ship(who, NOON).is_none());
        for version in 1..=5 {
            assert!(line.push(after(version * 1_000)));
            let now = after(version * 1_000 + 50);
            if line.take(who, now) {
                line.go_on(now + FIXING);
            }
            let shipped = line.ship(who, now + FIXING).unwrap();
            assert_eq!(i64::from(shipped.version), version);
            assert_eq!(shipped.commits.len(), 1);
            line.begins = None;
        }
        assert_eq!((line.version(), line.shipped.len()), (5, MOST_SHIPPED));
    }
}
