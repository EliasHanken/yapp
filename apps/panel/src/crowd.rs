//! Not more people at a bot than its maker's computer should have: the program starts anew for
//! every message, and anybody in the channel may write one.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::UserId;

/// What counts for the ones below.
const WHILE: Duration = Duration::from_secs(60);
/// Messages one person gets answered in that time.
const EACH: usize = 12;
/// And everybody together.
const ALL: usize = 60;
/// Messages of one person that wait or are being answered.
const EACH_AT_ONCE: usize = 2;
/// And of everybody. The program does one at a time.
const ALL_AT_ONCE: usize = 10;

/// Who is at it, and who was just now.
#[derive(Debug, Clone, Default)]
pub struct Crowd(Arc<Mutex<Inside>>);

#[derive(Debug, Default)]
struct Inside {
    came: VecDeque<(Instant, UserId)>,
    here: HashMap<UserId, usize>,
}

/// One message that may be answered, until this is dropped.
#[derive(Debug)]
pub struct Place {
    crowd: Crowd,
    who: UserId,
}

impl Crowd {
    /// A place for a message by `who`, unless there are too many. One that's refused doesn't
    /// count: whoever waits a minute gets in.
    pub fn enter(&self, who: UserId, now: Instant) -> Option<Place> {
        let mut inside = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        while (inside.came.front()).is_some_and(|(at, _)| now.duration_since(*at) >= WHILE) {
            inside.came.pop_front();
        }
        let theirs = inside.came.iter().filter(|(_, by)| *by == who).count();
        let here = inside.here.get(&who).copied().unwrap_or(0);
        let all_here: usize = inside.here.values().sum();
        let full = theirs >= EACH
            || inside.came.len() >= ALL
            || here >= EACH_AT_ONCE
            || all_here >= ALL_AT_ONCE;
        if full {
            return None;
        }
        inside.came.push_back((now, who));
        *inside.here.entry(who).or_default() += 1;
        Some(Place {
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

    #[test]
    fn one_person_cant_take_the_whole_bot() {
        let (crowd, now) = (Crowd::default(), Instant::now());
        let (mira, tom) = (UserId::new(), UserId::new());
        let held: Vec<_> = (0..EACH_AT_ONCE).map(|_| crowd.enter(mira, now)).collect();
        assert!(held.iter().all(Option::is_some));
        assert!(crowd.enter(mira, now).is_none());
        assert!(crowd.enter(tom, now).is_some());
        drop(held);
        for _ in EACH_AT_ONCE..EACH {
            assert!(crowd.enter(mira, now).is_some());
        }
        assert!(crowd.enter(mira, now).is_none(), "enough for this minute");
        assert!(crowd.enter(tom, now).is_some());
        assert!(crowd.enter(mira, now + WHILE).is_some());
    }

    #[test]
    fn everybody_together_has_a_limit_too() {
        let (crowd, now) = (Crowd::default(), Instant::now());
        let enter = |now| crowd.enter(UserId::new(), now);
        let held: Vec<_> = (0..ALL_AT_ONCE).map(|_| enter(now)).collect();
        assert!(held.iter().all(Option::is_some) && enter(now).is_none());
        drop(held);
        assert!((ALL_AT_ONCE..ALL).all(|_| enter(now).is_some()));
        assert!(enter(now).is_none());
        assert!(enter(now + WHILE).is_some());
    }
}
