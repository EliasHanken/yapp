//! The order in which people are told their lists. Two changes at once each read the list and
//! tell it, and what was read first can be ready last: told then, it would undo the other in
//! every app until the next change. So a turn is taken before reading, and a list is told only
//! if none read in a later turn was.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use yapp_domain::UserId;

#[derive(Debug, Default)]
pub struct Told {
    next: AtomicU64,
    /// The turn of the list each was told last, while the server runs: some bytes for
    /// everyone who schedules anything.
    last: Mutex<HashMap<UserId, u64>>,
}

impl Told {
    /// Taken once a change is saved, before the list is read.
    pub(super) fn turn(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// `tell` `author` the list read in `turn`, unless a later one was told.
    pub(super) fn in_turn(&self, author: UserId, turn: u64, tell: impl FnOnce()) {
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        if last.get(&author).is_some_and(|told| *told > turn) {
            return;
        }
        last.insert(author, turn);
        // Still locked, so that no other gets in between.
        tell();
    }
}
