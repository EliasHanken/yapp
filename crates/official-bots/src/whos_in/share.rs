//! Who may use how much of what the server lets the bot do. One bot serves a whole
//! workspace, with 30 messages and changes a minute, 5,000 a day, and 60 changes of what
//! it keeps a minute. Whatever people press or type, there must be some left for what
//! others were promised: that it's on, and the reminder.
//!
//! - **One person** changes their answers and asks only so often.
//! - **Cards and private answers** stop short of the limits, and wait or are left out.
//! - **Messages about a game** never wait here. They're counted, so the others make room.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use yapp_bot::types::UserId;

use crate::kit::rate::{Lately, MINUTE, Rate, Used};

/// One person's changes of their answers.
const CHANGES: Rate = Rate {
    most: 6.0,
    every: Duration::from_secs(10),
};
/// One person's questions.
const QUESTIONS: Rate = Rate {
    most: 5.0,
    every: Duration::from_secs(10 * 60),
};
/// What one person is told privately.
const TELLS: Rate = Rate {
    most: 1.0,
    every: Duration::from_secs(10),
};
/// Changes of cards, all together: 2,310 a day.
const CARDS: Rate = Rate {
    most: 150.0,
    every: Duration::from_secs(40),
};
/// What everyone is told privately, together: 1,445 a day.
const ALL_TELLS: Rate = Rate {
    most: 5.0,
    every: MINUTE,
};
/// How many writes the last minute may have had for a card to change, and for a private
/// answer: of 30, the rest is for messages.
const WRITES_FOR_CARDS: usize = 20;
const WRITES_FOR_TELLS: usize = 24;
/// How many changes of storage the last minute may have had for an answer to be stored at
/// once: of 60. Above it answers wait for the keeper, which stores many as one.
const STORED_FOR_ANSWERS: usize = 40;

#[derive(Default)]
struct OfOne {
    changes: Used,
    questions: Used,
    tells: Used,
}

#[derive(Default)]
struct All {
    writes: Lately,
    stored: Lately,
    cards: Used,
    tells: Used,
    people: HashMap<UserId, OfOne>,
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
            p.changes.now(&CHANGES) + p.questions.now(&QUESTIONS) + p.tells.now(&TELLS) > 0.0
        });
        f(all.people.entry(who).or_default())
    }

    /// Whether `who` may change an answer now, which counts.
    pub fn change(&self, who: UserId) -> bool {
        self.of_one(who, |p| p.changes.try_take(&CHANGES))
    }

    /// Whether `who` may ask now, which counts.
    pub fn question(&self, who: UserId) -> bool {
        self.of_one(who, |p| p.questions.try_take(&QUESTIONS))
    }

    /// Whether `who` may be told something privately now, which counts as a write.
    pub fn tell(&self, who: UserId) -> bool {
        if !self.of_one(who, |p| p.tells.try_take(&TELLS)) {
            return false;
        }
        let mut all = self.all();
        let may = all.writes.wait(WRITES_FOR_TELLS).is_zero() && all.tells.try_take(&ALL_TELLS);
        if may {
            all.writes.count();
        }
        may
    }

    /// How long until a card may change for no other reason than to be up to date.
    pub fn card_wait(&self) -> Duration {
        let mut all = self.all();
        all.writes
            .wait(WRITES_FOR_CARDS)
            .max(all.cards.wait(&CARDS))
    }

    /// A card changed, for whatever reason.
    pub fn count_card(&self) {
        let mut all = self.all();
        all.writes.count();
        all.cards.take(&CARDS);
    }

    /// A message was sent.
    pub fn count_message(&self) {
        self.all().writes.count();
    }

    /// How long until an answer may be stored at once.
    pub fn store_wait(&self) -> Duration {
        self.all().stored.wait(STORED_FOR_ANSWERS)
    }

    /// Something in storage changed.
    pub fn count_stored(&self) {
        self.all().stored.count();
    }
}
