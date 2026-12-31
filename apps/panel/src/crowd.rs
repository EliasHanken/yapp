//! Not more people at a bot than its maker's computer should have, and than the server lets it
//! answer: the program starts anew for every message, and anybody in the channel may write one.
//!
//! What the server allows is the bot's for everybody together, 30 messages a minute and 5,000 a
//! day. That it's too much is one of them too, so it isn't said to everyone who writes on: that would
//! use up what the others need.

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
/// How often in a minute people are told that it's too much, everybody together. Each hears it once,
/// and once more if it was only for a moment before.
const TOLD: usize = 8;
/// How often one person whose day is used up is told so.
const TOLD_A_DAY: usize = 10;
/// How many people are told in a day that the bot's day is used up: each once.
const TOLD_ITS_DAY: usize = 50;
/// Messages of one person that wait or are being answered.
const EACH_AT_ONCE: usize = 2;
/// And of everybody. The program does one at a time.
const ALL_AT_ONCE: usize = 10;

/// Why a message isn't answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// Theirs wait already. It's over once one is answered.
    Moment,
    /// They had what one person gets in a minute.
    Minute,
    /// Everybody together had, or too many wait.
    Busy,
    /// They had what one person gets in a day.
    TheirDay,
    /// Everybody together had.
    ItsDay,
}

impl Why {
    fn words(self) -> &'static str {
        match self {
            Why::Moment => "Two of yours are still waiting. Write again once one is answered.",
            Why::Minute => {
                "That's as much as one person can ask in a minute. Try again in a minute."
            }
            Why::Busy => "Too many right now. Try again in a minute.",
            Why::TheirDay => "That's as much as one person can ask in a day. Try again tomorrow.",
            Why::ItsDay => {
                "That's as much as everybody together can ask in a day. Try again later or tomorrow."
            }
        }
    }
}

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
    /// Not an answer, but that it's too much.
    refused: Option<Why>,
}

/// What becomes of a message.
#[derive(Debug)]
pub enum Entry {
    /// It's answered.
    Answer(Place),
    /// It isn't, and whoever wrote it is told why.
    Refuse(&'static str),
    /// It isn't, and they were told already, or too many others were.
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
        let (mut theirs, mut all, mut told, mut told_all) = (0, 0, Vec::new(), 0);
        for said in (inside.said.iter().rev()).take_while(|said| within(said, MINUTE)) {
            if let Some(why) = said.refused {
                told_all += 1;
                told.extend((said.to == who).then_some(why));
            } else {
                all += 1;
                theirs += usize::from(said.to == who);
            }
        }
        let here = inside.here.get(&who).copied().unwrap_or(0);
        let all_here: usize = inside.here.values().sum();

        // What lasts longest comes first.
        let refused = if inside.said.len() >= ALL_A_DAY {
            Some(Why::ItsDay)
        } else if today >= EACH_A_DAY {
            Some(Why::TheirDay)
        } else if theirs >= EACH {
            Some(Why::Minute)
        } else if all >= ALL || all_here >= ALL_AT_ONCE {
            Some(Why::Busy)
        } else if here >= EACH_AT_ONCE {
            Some(Why::Moment)
        } else {
            None
        };
        if let Some(why) = refused {
            let is_news = match why {
                Why::Moment => told.is_empty(),
                Why::Minute | Why::Busy => told.iter().all(|told| *told == Why::Moment),
                Why::TheirDay => {
                    today < EACH_A_DAY + TOLD_A_DAY && told.iter().all(|told| *told == Why::Moment)
                }
                Why::ItsDay => inside.may_hear_of_its_day(who),
            };
            if !is_news || told_all >= TOLD {
                return Entry::Ignore;
            }
        }
        inside.said.push_back(Said {
            at: now,
            to: who,
            refused,
        });
        if let Some(why) = refused {
            return Entry::Refuse(why.words());
        }
        *inside.here.entry(who).or_default() += 1;
        Entry::Answer(Place {
            crowd: self.clone(),
            who,
        })
    }
}

impl Inside {
    /// Whether `who` may be told that the bot's day is used up. It costs some of what's left of that
    /// day, so nobody hears it twice.
    fn may_hear_of_its_day(&self, who: UserId) -> bool {
        let mut heard = (self.said.iter()).filter(|said| said.refused == Some(Why::ItsDay));
        heard.clone().count() < TOLD_ITS_DAY && heard.all(|said| said.to != who)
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

    fn is_told(entry: &Entry, why: Why) -> bool {
        matches!(entry, Entry::Refuse(words) if *words == why.words())
    }

    #[test]
    fn one_person_cant_take_the_whole_bot() {
        let (crowd, now) = (Crowd::default(), Instant::now());
        let (mira, tom) = (UserId::new(), UserId::new());
        let held: Vec<_> = (0..EACH_AT_ONCE).map(|_| crowd.enter(mira, now)).collect();
        assert!(held.iter().all(is_in));
        assert!(is_told(&crowd.enter(mira, now), Why::Moment));
        assert!(matches!(crowd.enter(mira, now), Entry::Ignore), "said");
        assert!(is_in(&crowd.enter(tom, now)));
        drop(held);
        for _ in EACH_AT_ONCE..EACH {
            assert!(is_in(&crowd.enter(mira, now)));
        }
        assert!(is_told(&crowd.enter(mira, now), Why::Minute), "it's more");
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
        assert!(held.iter().all(is_in) && is_told(&enter(now), Why::Busy));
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
        assert!(ALL + TOLD < a_minute && ALL_A_DAY + TOLD_ITS_DAY < a_day);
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
                    let their_day = why == Why::TheirDay.words();
                    assert_eq!(their_day, said > EACH_A_DAY, "{said}");
                }
                Entry::Answer(_) => said += 1,
            }
        }
        assert_eq!(said, EACH_A_DAY + TOLD_A_DAY);
        assert!(is_in(&crowd.enter(UserId::new(), last)));
        assert!(is_in(&crowd.enter(mira, last + DAY)));
    }

    #[test]
    fn who_had_a_minutes_worth_isnt_told_of_a_moment() {
        let (crowd, now) = (Crowd::default(), Instant::now());
        let mira = UserId::new();
        assert!((0..EACH).all(|_| is_in(&crowd.enter(mira, now))));
        assert!(is_told(&crowd.enter(mira, now), Why::Minute));
        // A few seconds before the minute is over, and after it with two waiting.
        let later = now + MINUTE - Duration::from_secs(5);
        assert!(matches!(crowd.enter(mira, later), Entry::Ignore));
        let after = now + MINUTE;
        let held: Vec<_> = (0..EACH_AT_ONCE)
            .map(|_| crowd.enter(mira, after))
            .collect();
        assert!(held.iter().all(is_in));
        assert!(is_told(&crowd.enter(mira, after), Why::Moment));
    }

    /// Everybody may hear that the bot's day is used up, and nobody can make it say so again and
    /// again.
    #[test]
    fn when_its_day_is_used_up_each_is_told_once() {
        let (crowd, start) = (Crowd::default(), Instant::now());
        let people = ALL_A_DAY / ALL;
        for minute in 0..people {
            let now = start + MINUTE * u32::try_from(minute).unwrap();
            assert!((0..ALL).all(|_| is_in(&crowd.enter(UserId::new(), now))));
        }
        let now = start + MINUTE * u32::try_from(people).unwrap();
        let mira = UserId::new();
        assert!(is_told(&crowd.enter(mira, now), Why::ItsDay));
        let mut told = 1;
        for n in 1..600 {
            let now = now + Duration::from_secs(10 * n);
            assert!(matches!(crowd.enter(mira, now), Entry::Ignore));
            match crowd.enter(UserId::new(), now) {
                Entry::Refuse(words) => {
                    assert_eq!(words, Why::ItsDay.words());
                    told += 1;
                }
                other => assert!(matches!(other, Entry::Ignore), "{other:?}"),
            }
        }
        assert_eq!(told, TOLD_ITS_DAY);
        assert!(is_in(&crowd.enter(mira, now + DAY)));
    }
}
