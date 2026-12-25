//! What's known about one thing, from its answers and the silences between them. Nothing
//! here talks to anyone, so every case can be tested with a made-up clock.
//!
//! It never says more than it knows: a bot that was off for an hour can't tell when in that
//! hour something broke, so it says when it last saw it well.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use yapp_bot::types::UserId;

use crate::source::{Answer, Row, State};

/// So many times without an answer before it says so: one can be a hiccup.
const MISSES: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Health {
    /// Never answered, never given up on.
    #[default]
    New,
    Up,
    Trouble,
    Down,
    /// It doesn't answer, so nobody knows.
    Silent,
}

impl Health {
    /// Something for a person to look into.
    pub fn is_bad(self) -> bool {
        matches!(self, Health::Trouble | Health::Down | Health::Silent)
    }
}

/// When something began, as well as it's known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Since {
    /// Then, give or take one look.
    At(OffsetDateTime),
    /// Some time after this, the last time it was seen before.
    After(OffsetDateTime),
    /// Before this, the first time anyone looked.
    Before(OffsetDateTime),
}

impl Since {
    fn moment(self) -> OffsetDateTime {
        match self {
            Since::At(at) | Since::After(at) | Since::Before(at) => at,
        }
    }
}

/// The last time something was wrong, now over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outage {
    /// How bad it was at its worst.
    pub worst: Health,
    pub from: Since,
    pub until: Since,
}

/// What's known about one thing. Kept in the bot's storage, so a restart changes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub health: Health,
    pub since: Option<Since>,
    pub why: Option<String>,
    #[serde(skip)]
    pub rows: Vec<Row>,
    /// The last look, answered or not, and the last answer.
    pub looked: Option<OffsetDateTime>,
    pub heard: Option<OffsetDateTime>,
    misses: u8,
    /// Who said they're on it.
    pub on_it: Vec<UserId>,
    /// While something's wrong: the worst it was, and since when.
    bad: Option<(Health, Since)>,
    pub last: Option<Outage>,
}

impl Watch {
    /// It was asked at `now` and answered, or didn't. It's asked again `every` so often.
    pub fn looked(&mut self, answer: Option<Answer>, now: OffsetDateTime, every: Duration) {
        // Nobody looked for a while: this bot, or the whole computer, was off.
        let gap = self.looked.is_some_and(|last| now - last > every * 3);
        match answer {
            Some(answer) => self.answered(answer, now, gap),
            None => self.missed(now),
        }
        self.looked = Some(now);
    }

    fn answered(&mut self, answer: Answer, now: OffsetDateTime, gap: bool) {
        let health = match answer.state {
            State::Up => Health::Up,
            State::Trouble => Health::Trouble,
            State::Down => Health::Down,
        };
        // Its own word for it, unless its clock is ahead of ours.
        let said = answer.since.filter(|at| *at <= now);
        if health != self.health {
            let since = match (said, self.heard) {
                (Some(at), _) => Since::At(at),
                (None, None) => Since::Before(now),
                (None, Some(heard)) if gap => Since::After(heard),
                (None, Some(_)) => Since::At(now),
            };
            self.became(health, since, now, gap);
        } else if let Some(at) = said {
            // The same as before, but it may have begun anew in between.
            self.since = Some(Since::At(at));
        }
        self.why = answer.why;
        self.rows = answer.rows;
        self.heard = Some(now);
        self.misses = 0;
    }

    fn missed(&mut self, now: OffsetDateTime) {
        self.misses = self.misses.saturating_add(1);
        if self.misses < MISSES || self.health == Health::Silent {
            return;
        }
        let since = match self.heard {
            Some(heard) => Since::After(heard),
            None => Since::Before(now),
        };
        let before = match self.health {
            Health::Down => Some("It was down when I last heard from it."),
            Health::Trouble => Some("Something was wrong when I last heard from it."),
            Health::New | Health::Up | Health::Silent => None,
        };
        self.became(Health::Silent, since, now, false);
        self.why = before.map(str::to_owned);
        self.rows.clear();
    }

    fn became(&mut self, health: Health, since: Since, now: OffsetDateTime, gap: bool) {
        self.health = health;
        self.since = Some(since);
        if health.is_bad() {
            let (worst, from) = self.bad.unwrap_or((health, since));
            // Not hearing from it isn't worse than knowing it's down.
            let worst = match (worst, health) {
                (Health::Down, _) | (_, Health::Down) => Health::Down,
                (Health::Silent, _) => health,
                (worst, _) => worst,
            };
            self.bad = Some((worst, from));
        } else if let Some((worst, from)) = self.bad.take() {
            // "Up since" ends the outage, if it began after it: a program that was only
            // stuck has been up all along.
            let until = match since {
                Since::At(at) if at > from.moment() => since,
                _ if gap => Since::Before(now),
                _ => Since::At(now),
            };
            self.last = Some(Outage { worst, from, until });
            self.on_it.clear();
        }
    }

    /// `who` is on it, or not after all. Says whether there's anything to be on.
    pub fn take_on(&mut self, who: UserId) -> bool {
        if !self.health.is_bad() {
            return false;
        }
        match self.on_it.iter().position(|on| *on == who) {
            Some(at) => drop(self.on_it.remove(at)),
            None => self.on_it.push(who),
        }
        true
    }

    /// What's worth changing the message for at once.
    pub fn news(&self) -> News {
        News {
            health: self.health,
            since: self.since,
            why: self.why.clone(),
            on_it: self.on_it.clone(),
        }
    }
}

/// See [`Watch::news`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct News {
    health: Health,
    since: Option<Since>,
    why: Option<String>,
    on_it: Vec<UserId>,
}

impl Outage {
    /// "12 minutes", or "up to 3 hours" if part of it is a guess.
    pub fn length(&self) -> String {
        let long = long(self.until.moment() - self.from.moment());
        match (self.from, self.until) {
            (Since::At(_), Since::At(_)) => long,
            (Since::Before(_), Since::Before(_)) => format!("about {long}"),
            (Since::Before(_), _) => format!("at least {long}"),
            _ => format!("up to {long}"),
        }
    }
}

/// A length of time in words, no finer than anyone needs.
fn long(length: Duration) -> String {
    let count = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let minutes = length.whole_minutes();
    match minutes {
        ..1 => "less than a minute".to_owned(),
        1..120 => count(minutes, "minute"),
        120..2880 => count(minutes / 60, "hour"),
        _ => count(minutes / 1440, "day"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use time::macros::datetime;

    const NOON: OffsetDateTime = datetime!(2026-12-24 12:00 UTC);
    const EVERY: Duration = Duration::seconds(30);

    /// A thing looked at every 30 seconds, from noon.
    struct Day {
        watch: Watch,
        now: OffsetDateTime,
    }

    impl Day {
        fn new() -> Day {
            Day {
                watch: Watch::default(),
                now: NOON,
            }
        }

        /// It answers `answer` for `minutes`; `None` is no answer.
        fn is(&mut self, answer: Option<Answer>, minutes: i64) -> &mut Day {
            for _ in 0..minutes * 2 {
                self.watch.looked(answer.clone(), self.now, EVERY);
                self.now += EVERY;
            }
            self
        }

        fn bot_off(&mut self, minutes: i64) -> &mut Day {
            self.now += Duration::minutes(minutes);
            self
        }
    }

    fn just(state: State) -> Option<Answer> {
        Some(Answer::plain(state))
    }

    fn at(minutes: i64) -> OffsetDateTime {
        NOON + Duration::minutes(minutes)
    }

    #[test]
    fn down_and_back_says_since_when_and_how_long() {
        let mut day = Day::new();
        day.is(just(State::Up), 10).is(just(State::Down), 12);
        assert_eq!(day.watch.health, Health::Down);
        assert_eq!(day.watch.since, Some(Since::At(at(10))));

        day.is(just(State::Up), 1);
        assert_eq!(day.watch.health, Health::Up);
        let last = day.watch.last.as_ref().unwrap();
        assert_eq!(last.worst, Health::Down);
        assert_eq!(last.length(), "12 minutes");
    }

    #[test]
    fn its_own_word_for_since_when_goes_first() {
        let mut day = Day::new();
        day.is(just(State::Up), 10);
        let down = Answer {
            since: Some(at(9)),
            ..Answer::plain(State::Down)
        };
        day.is(Some(down), 5);
        assert_eq!(day.watch.since, Some(Since::At(at(9))));
        // Up again since a moment before we looked.
        let up = Answer {
            since: Some(at(14)),
            ..Answer::plain(State::Up)
        };
        day.is(Some(up), 1);
        assert_eq!(day.watch.last.as_ref().unwrap().length(), "5 minutes");
    }

    #[test]
    fn a_program_that_was_only_stuck_was_away_until_it_answered() {
        let up = Answer {
            since: Some(NOON - Duration::DAY),
            ..Answer::plain(State::Up)
        };
        let mut day = Day::new();
        day.is(Some(up.clone()), 10).is(just(State::Down), 7);
        day.is(Some(up), 1);
        assert_eq!(day.watch.last.as_ref().unwrap().length(), "7 minutes");
    }

    #[test]
    fn one_missed_answer_is_a_hiccup_and_two_are_silence() {
        let mut day = Day::new();
        day.is(just(State::Up), 10);
        let last_heard = day.now - EVERY;
        day.watch.looked(None, day.now, EVERY);
        assert_eq!(day.watch.health, Health::Up);
        day.watch.looked(None, day.now + EVERY, EVERY);
        assert_eq!(day.watch.health, Health::Silent);
        assert_eq!(day.watch.since, Some(Since::After(last_heard)));
    }

    #[test]
    fn silence_while_it_is_down_keeps_what_was_known() {
        let mut day = Day::new();
        day.is(just(State::Up), 10).is(just(State::Down), 5);
        let me = UserId::new();
        assert!(day.watch.take_on(me));
        day.is(None, 5);
        assert_eq!(day.watch.health, Health::Silent);
        assert!(day.watch.why.as_ref().unwrap().contains("was down"));
        assert_eq!(day.watch.on_it, [me]);

        day.is(just(State::Up), 1);
        let last = day.watch.last.as_ref().unwrap();
        assert_eq!(
            (last.worst, last.length().as_str()),
            (Health::Down, "10 minutes")
        );
        assert!(day.watch.on_it.is_empty());
    }

    #[test]
    fn what_happened_while_the_bot_was_off_is_not_made_up() {
        let mut day = Day::new();
        day.is(just(State::Up), 10);
        let seen_up = day.now - EVERY;
        day.bot_off(180).is(just(State::Down), 1);
        assert_eq!(day.watch.since, Some(Since::After(seen_up)));
        day.is(just(State::Up), 1);
        assert_eq!(day.watch.last.as_ref().unwrap().length(), "up to 3 hours");
    }

    #[test]
    fn down_at_the_first_look_has_no_beginning() {
        let mut day = Day::new();
        day.is(just(State::Down), 5);
        assert_eq!(day.watch.since, Some(Since::Before(NOON)));
        day.is(just(State::Up), 1);
        assert_eq!(
            day.watch.last.as_ref().unwrap().length(),
            "at least 5 minutes"
        );
    }

    #[test]
    fn a_restart_of_the_bot_forgets_nothing() {
        let mut day = Day::new();
        day.is(just(State::Up), 10).is(just(State::Down), 5);
        day.watch.take_on(UserId::new());
        let kept = serde_json::to_string(&day.watch).unwrap();
        assert_eq!(serde_json::from_str::<Watch>(&kept).unwrap(), day.watch);
    }

    #[test]
    fn new_numbers_are_not_news() {
        let players = |n: &str| Answer {
            rows: vec![Row {
                title: "Players".to_owned(),
                value: n.to_owned(),
            }],
            ..Answer::plain(State::Up)
        };
        let mut day = Day::new();
        day.is(Some(players("3")), 5);
        let news = day.watch.news();
        day.is(Some(players("4")), 5);
        assert_eq!(day.watch.news(), news);
        day.is(just(State::Trouble), 1);
        assert_ne!(day.watch.news(), news);
    }

    #[test]
    fn i_am_on_it_and_not_after_all() {
        let mut day = Day::new();
        let me = UserId::new();
        day.is(just(State::Up), 1);
        assert!(!day.watch.take_on(me), "nothing to be on");
        day.is(just(State::Down), 1);
        assert!(day.watch.take_on(me));
        assert_eq!(day.watch.on_it, [me]);
        assert!(day.watch.take_on(me));
        assert!(day.watch.on_it.is_empty());
    }

    #[test]
    fn lengths_are_said_the_way_people_do() {
        let said = |minutes| long(Duration::minutes(minutes));
        assert_eq!(said(0), "less than a minute");
        assert_eq!(said(1), "1 minute");
        assert_eq!(said(119), "119 minutes");
        assert_eq!(said(200), "3 hours");
        assert_eq!(said(60 * 24 * 3), "3 days");
    }
}
