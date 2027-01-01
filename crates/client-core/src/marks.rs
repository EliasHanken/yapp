//! Which messages you saved, and which are pinned in the channels you looked at: as the
//! server last said, with your changes on their way over it ([`crate::at_once`]). The
//! server doesn't tell of others' pins, or of what your other devices save: they're known
//! once a list is read again.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use yapp_domain::{ChannelId, MessageId};

use crate::at_once::AtOnce;

/// A list messages are put on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum List {
    Saved,
    PinnedIn(ChannelId),
}

#[derive(Default)]
pub(crate) struct Marks {
    held: Mutex<HashMap<List, Held>>,
    pub(crate) on_their_way: AtOnce<(List, MessageId), bool>,
}

/// A list as the server last said.
#[derive(Default)]
struct Held {
    on: HashSet<MessageId>,
    /// Counts the reads begun and the changes answered, so it's known which came first.
    count: u64,
    /// The read begun last of those that are in.
    read: u64,
    /// Your changes answered since that one was begun: it may not have them.
    changed: HashMap<MessageId, u64>,
}

/// When a read of a list was begun.
#[derive(Clone, Copy)]
pub(crate) struct Begun(u64);

impl Marks {
    fn lock(&self) -> MutexGuard<'_, HashMap<List, Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `message` shows as on `list`.
    pub(crate) fn has(&self, list: List, message: MessageId) -> bool {
        // Looked at first, as in [`crate::at_once::Over`]: one that's over in between is held.
        let yours = self.on_their_way.shown(&(list, message));
        yours.unwrap_or_else(|| {
            let held = self.lock();
            held.get(&list).is_some_and(|h| h.on.contains(&message))
        })
    }

    /// The server took your change.
    pub(crate) fn changed(&self, list: List, message: MessageId, on: bool) {
        let mut all = self.lock();
        let held = all.entry(list).or_default();
        held.count += 1;
        held.changed.insert(message, held.count);
        match on {
            true => held.on.insert(message),
            false => held.on.remove(&message),
        };
    }

    /// Before the server is asked for `list`.
    pub(crate) fn begin(&self, list: List) -> Begun {
        let mut all = self.lock();
        let held = all.entry(list).or_default();
        held.count += 1;
        Begun(held.count)
    }

    /// The server answered the read `begun` then with `messages`. What you changed since
    /// stays, and an answer older than the last one counts for nothing.
    pub(crate) fn read(&self, list: List, begun: Begun, messages: impl Iterator<Item = MessageId>) {
        let mut all = self.lock();
        let held = all.entry(list).or_default();
        if begun.0 < held.read {
            return;
        }
        held.read = begun.0;
        held.changed.retain(|_, at| *at > begun.0);
        let mut on: HashSet<MessageId> = messages.collect();
        for message in held.changed.keys() {
            match held.on.contains(message) {
                true => on.insert(*message),
                false => on.remove(message),
            };
        }
        held.on = on;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_takes_nothing_back_that_you_changed_since_it_was_asked_for() {
        let (marks, list) = (Marks::default(), List::Saved);
        let [old, new, theirs] = [(); 3].map(|()| MessageId::new());
        let has = |m| marks.has(list, m);
        marks.changed(list, old, true);
        let begun = marks.begin(list);
        marks.changed(list, old, false);
        marks.changed(list, new, true);
        marks.read(list, begun, [old, theirs].into_iter());
        assert_eq!((has(old), has(new), has(theirs)), (false, true, true));

        let begun = marks.begin(list);
        marks.read(list, begun, std::iter::once(old));
        assert_eq!((has(old), has(new), has(theirs)), (true, false, false));
        let other = List::PinnedIn(ChannelId::new());
        assert!(!marks.has(other, old), "each list for itself");
    }

    #[test]
    fn an_answer_that_was_asked_for_before_the_last_one_counts_for_nothing() {
        let (marks, list) = (Marks::default(), List::PinnedIn(ChannelId::new()));
        let message = MessageId::new();
        let (first, second) = (marks.begin(list), marks.begin(list));
        marks.read(list, second, std::iter::once(message));
        marks.read(list, first, std::iter::empty());
        assert!(marks.has(list, message));
    }
}
