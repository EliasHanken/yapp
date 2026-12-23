//! Who may use how much of what the server lets the bot do: 30 messages and changes a
//! minute for a whole workspace, one a second in a channel, and 5,000 a day. A game that
//! waits for its next move or question goes first; who joined or answered, results of
//! daily puzzles and private answers, only while there's plenty.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use yapp_bot::types::{ChannelId, UserId};

use crate::kit::rate::{Lately, Rate, Used};

/// Between two changes in one channel: the server wants a second.
const APART: Duration = Duration::from_millis(1050);
/// How many writes the last minute may have had for a change people wait for, one they
/// don't, and a private answer: of 30, the rest is for new games.
const WRITES_FOR_PLAY: usize = 27;
const WRITES_FOR_NEWS: usize = 15;
const WRITES_FOR_TELLS: usize = 20;

/// What one person is told privately.
const TELLS: Rate = Rate {
    most: 2.0,
    every: Duration::from_secs(8),
};
/// Games one person starts, and lists of scores they ask for.
const STARTS: Rate = Rate {
    most: 8.0,
    every: Duration::from_secs(2 * 60),
};
/// Games started by everyone together. One takes up to 30 writes: at most 4,320 in the
/// busiest day.
const ALL_STARTS: Rate = Rate {
    most: 60.0,
    every: Duration::from_secs(17 * 60),
};
/// Results of daily puzzles one person pastes: they may have a few of them.
const RESULTS: Rate = Rate {
    most: 8.0,
    every: Duration::from_secs(2 * 60),
};
/// Those of everyone together. One takes two writes, the card and an answer: at most 600
/// in the busiest day, which is 4,920 with the games.
const ALL_RESULTS: Rate = Rate {
    most: 60.0,
    every: Duration::from_secs(6 * 60),
};
/// Each list of scores posted in one channel.
const LISTS: Rate = Rate {
    most: 1.0,
    every: Duration::from_secs(60),
};

#[derive(Default)]
struct OfOne {
    tells: Used,
    starts: Used,
    results: Used,
}

#[derive(Default)]
struct All {
    writes: Lately,
    starts: Used,
    results: Used,
    people: HashMap<UserId, OfOne>,
    channels: HashMap<ChannelId, OfChannel>,
}

#[derive(Default)]
struct OfChannel {
    last: Option<Instant>,
    /// When each [`List`] was posted.
    lists: [Used; 2],
}

/// A list of scores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// Of the games played here.
    Games,
    /// Of daily puzzles.
    Daily,
}

/// What was used lately, in memory: after a restart everyone starts afresh.
#[derive(Default)]
pub struct Shares(Mutex<All>);

impl Shares {
    fn all(&self) -> MutexGuard<'_, All> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn of_one<T>(&self, who: UserId, f: impl FnOnce(&mut OfOne) -> T) -> T {
        let mut all = self.all();
        all.people.retain(|_, p| {
            p.tells.now(&TELLS) + p.starts.now(&STARTS) + p.results.now(&RESULTS) > 0.0
        });
        f(all.people.entry(who).or_default())
    }

    /// Whether `who` may start a game now, which counts.
    pub fn start(&self, who: UserId) -> bool {
        self.of_one(who, |p| p.starts.try_take(&STARTS)) && self.all().starts.try_take(&ALL_STARTS)
    }

    /// Whether a result `who` pasted may count now, which counts.
    pub fn result(&self, who: UserId) -> bool {
        self.of_one(who, |p| p.results.try_take(&RESULTS))
            && self.all().results.try_take(&ALL_RESULTS)
    }

    /// Whether `who` may have `list` of `channel` posted now, which counts.
    pub fn list(&self, who: UserId, channel: ChannelId, list: List) -> bool {
        let mut all = self.all();
        all.channels.retain(|_, c| {
            c.last.is_some_and(|at| at.elapsed() < APART)
                || c.lists.iter().any(|l| l.now(&LISTS) > 0.0)
        });
        let lists = &mut all.channels.entry(channel).or_default().lists;
        if !lists[list as usize].try_take(&LISTS) {
            return false;
        }
        drop(all);
        self.of_one(who, |p| p.starts.try_take(&STARTS))
    }

    /// Whether `who` may be told something privately now, which counts as a write.
    pub fn tell(&self, who: UserId) -> bool {
        if !self.of_one(who, |p| p.tells.try_take(&TELLS)) {
            return false;
        }
        let mut all = self.all();
        let may = all.writes.wait(WRITES_FOR_TELLS).is_zero();
        if may {
            all.writes.count();
        }
        may
    }

    /// Take the right to change a message in `channel` now, or how long until there may be
    /// one. `awaited`: people can't play on without it.
    pub fn change(&self, channel: ChannelId, awaited: bool) -> Result<(), Duration> {
        let mut all = self.all();
        let most = if awaited {
            WRITES_FOR_PLAY
        } else {
            WRITES_FOR_NEWS
        };
        let last = all.channels.get(&channel).and_then(|c| c.last);
        let apart = last.map_or(Duration::ZERO, |at| APART.saturating_sub(at.elapsed()));
        let wait = all.writes.wait(most).max(apart);
        if !wait.is_zero() {
            return Err(wait);
        }
        all.writes.count();
        all.channels.entry(channel).or_default().last = Some(Instant::now());
        Ok(())
    }

    /// A message was posted.
    pub fn count_post(&self) {
        self.all().writes.count();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_move_still_goes_when_news_has_to_wait() {
        let shares = Shares::default();
        let channel = ChannelId::new();
        assert_eq!(shares.change(channel, true), Ok(()));
        assert_eq!(shares.change(channel, true), Err(APART), "one a second");
        assert_eq!(shares.change(ChannelId::new(), true), Ok(()));
        for _ in 2..WRITES_FOR_NEWS {
            shares.count_post();
        }
        tokio::time::sleep(APART).await;
        assert!(shares.change(channel, false).is_err());
        assert_eq!(shares.change(channel, true), Ok(()));
    }

    #[tokio::test(start_paused = true)]
    async fn one_person_starts_only_so_many_and_everyone_too() {
        let shares = Shares::default();
        let ada = UserId::new();
        let started = (0..20).filter(|_| shares.start(ada)).count();
        assert_eq!(started, 8);
        let all = (0..200).filter(|_| shares.start(UserId::new())).count();
        assert_eq!(all, 52);
        tokio::time::sleep(ALL_STARTS.every).await;
        assert!(shares.start(ada));
    }

    #[tokio::test(start_paused = true)]
    async fn results_have_their_own_share_and_a_day_fits() {
        let shares = Shares::default();
        let ada = UserId::new();
        assert_eq!((0..20).filter(|_| shares.result(ada)).count(), 8);
        assert!(shares.start(ada), "a game can still start");
        let all = (0..200).filter(|_| shares.result(UserId::new())).count();
        assert_eq!(all, 52);
        let a_day = |rate: &Rate| rate.most + 86_400.0 / rate.every.as_secs_f64();
        let writes = 30.0 * a_day(&ALL_STARTS) + 2.0 * a_day(&ALL_RESULTS);
        assert!(writes < 5000.0, "{writes}");
    }

    #[tokio::test(start_paused = true)]
    async fn scores_are_posted_once_a_minute_in_a_channel() {
        let shares = Shares::default();
        let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
        assert!(shares.list(ada, here, List::Games));
        assert!(!shares.list(bo, here, List::Games));
        assert!(shares.list(bo, here, List::Daily), "each has its own");
        assert!(shares.list(bo, ChannelId::new(), List::Games));
        tokio::time::sleep(LISTS.every).await;
        assert!(shares.list(bo, here, List::Games));
    }
}
