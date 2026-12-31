//! Not more people at a bot than its maker's computer should have, and than the server lets it
//! answer: the program starts anew for every message, and anybody in the channel may write one.
//!
//! What the server allows is the bot's for everybody together, 30 messages a minute and 5,000 a
//! day. "Too many right now" is one of them too, so it isn't said to everyone who writes on: that
//! would use up what the others need.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::UserId;

const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Messages one person gets answered in a minute, and in a day.
const EACH: usize = 12;
const EACH_A_DAY: usize = 300;
/// And everybody together.
const ALL: usize = 20;
const ALL_A_DAY: usize = 4_800;
/// How often in a minute people are told that it's too much: each once, and everybody together.
const TOLD: usize = 8;
/// How often one person whose day is used up is told so.
const TOLD_A_DAY: usize = 10;
/// Messages of one person that wait or are being answered.
const EACH_AT_ONCE: usize = 2;
/// And of everybody. The program does one at a time.
const ALL_AT_ONCE: usize = 10;

const TOO_MANY: &str = "Too many right now. Try again in a minute.";
const ENOUGH: &str = "That's as much as one person can ask in a day. Try again tomorrow.";

/// Who is at it, and who was.
#[derive(Debug, Clone, Default)]
pub struct Crowd(Arc<Mutex<Inside>>);

#[derive(Debug, Default)]
struct Inside {
    /// What the bot said in the last day, or will.
    said: VecDeque<Said>,
    here: HashMap<UserId, usize>,
}

#[derive(Debug)]
struct Said {
    at: Instant,
    to: UserId,
    /// That it's too much, and not an answer.
    refused: bool,
}

/// What becomes of a message.
#[derive(Debug)]
pub enum Entry {
    /// It's answered.
    Answer(Place),
    /// It isn't, and whoever wrote it is told why.
    Refuse(&'static str),
    /// It isn't, and they were told just now.
    Ignore,
}

/// One message that may be answered, until this is dropped.
#[derive(Debug)]
pub struct Place {
    crowd: Crowd,
    who: UserId,
}

impl Crowd {
    /// What becomes of a message by `who`. Whoever waits a minute gets in, until their day is
    /// used up.
    pub fn enter(&self, who: UserId, now: Instant) -> Entry {
        let mut inside = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let within = |said: &Said, time| now.duration_since(said.at) < time;
        while (inside.said.front()).is_some_and(|said| !within(said, DAY)) {
            inside.said.pop_front();
        }
        let today = inside.said.iter().filter(|said| said.to == who).count();
        let (mut theirs, mut all, mut told, mut told_all) = (0, 0, false, 0);
        for said in (inside.said.iter().rev()).take_while(|said| within(said, MINUTE)) {
            if said.refused {
                told_all += 1;
                told |= said.to == who;
            } else {
                all += 1;
                theirs += usize::from(said.to == who);
            }
        }
        let here = inside.here.get(&who).copied().unwrap_or(0);
        let all_here: usize = inside.here.values().sum();
        let room = inside.said.len() < ALL_A_DAY;

        let fits = today < EACH_A_DAY
            && theirs < EACH
            && all < ALL
            && here < EACH_AT_ONCE
            && all_here < ALL_AT_ONCE;
        let may_be_told = today < EACH_A_DAY + TOLD_A_DAY && !told && told_all < TOLD;
        if !room || !(fits || may_be_told) {
            return Entry::Ignore;
        }
        inside.said.push_back(Said {
            at: now,
            to: who,
            refused: !fits,
        });
        if !fits {
            return Entry::Refuse(if today < EACH_A_DAY { TOO_MANY } else { ENOUGH });
        }
        *inside.here.entry(who).or_default() += 1;
        Entry::Answer(Place {
            crowd: self.clone(),
            who,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut inside = self.crowd.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(here) = inside.here.get_mut(&self.who) {
            *here -= 1;
            if *here == 0 {
                inside.here.remove(&self.who);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_in(entry: &Entry) -> bool {
        matches!(entry, Entry::Answer(_))
    }

    #[test]
    fn one_person_cant_take_the_whole_bot() {
        let (crowd, now) = (Crowd::default(), Instant::now());
        let (mira, tom) = (UserId::new(), UserId::new());
        let held: Vec<_> = (0..EACH_AT_ONCE).map(|_| crowd.enter(mira, now)).collect();
        assert!(held.iter().all(is_in));
        assert!(matches!(crowd.enter(mira, now), Entry::Refuse(TOO_MANY)));
        assert!(is_in(&crowd.enter(tom, now)));
        drop(held);
        for _ in EACH_AT_ONCE..EACH {
            assert!(is_in(&crowd.enter(mira, now)));
        }
        let more = crowd.enter(mira, now);
        assert!(matches!(more, Entry::Ignore), "enough, and they know");
        assert!(is_in(&crowd.enter(tom, now)));
        assert!(is_in(&crowd.enter(mira, now + MINUTE)));
    }

    #[test]
    fn everybody_together_has_a_limit_too() {
        let (crowd, now) = (Crowd::default(), Instant::now());
        let enter = |now| crowd.enter(UserId::new(), now);
        let held: Vec<_> = (0..ALL_AT_ONCE).map(|_| enter(now)).collect();
        assert!(held.iter().all(is_in) && !is_in(&enter(now)));
        drop(held);
        assert!((ALL_AT_ONCE..ALL).all(|_| is_in(&enter(now))));
        assert!(!is_in(&enter(now)));
        assert!(is_in(&enter(now + MINUTE)));
    }

    /// The server counts every message, of whatever kind.
    #[test]
    fn it_never_says_more_than_the_server_takes() {
        let (crowd, now) = (Crowd::default(), Instant::now());
        let said = (0..500).filter(|_| !matches!(crowd.enter(UserId::new(), now), Entry::Ignore));
        assert_eq!(said.count(), ALL + TOLD);
        let (a_minute, a_day) = (30, 5_000);
        assert!(ALL + TOLD < a_minute && ALL_A_DAY < a_day);
    }

    #[test]
    fn one_persons_day_isnt_everybodys() {
        let (crowd, start) = (Crowd::default(), Instant::now());
        let mira = UserId::new();
        let (mut said, mut last) = (0, start);
        // Every four seconds until the evening.
        for n in 0..15_000 {
            last = start + Duration::from_secs(4 * n);
            match crowd.enter(mira, last) {
                Entry::Ignore => {}
                Entry::Refuse(why) => {
                    said += 1;
                    assert_eq!(why == ENOUGH, said > EACH_A_DAY, "{said}");
                }
                Entry::Answer(_) => said += 1,
            }
        }
        assert_eq!(said, EACH_A_DAY + TOLD_A_DAY);
        assert!(is_in(&crowd.enter(UserId::new(), last)));
        assert!(is_in(&crowd.enter(mira, last + DAY)));
    }
}
