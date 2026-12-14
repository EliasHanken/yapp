//! A set of message ids kept in step with the server: changed here at once when you act
//! (optimistically), and replaced by a load only if nothing changed while it was in
//! flight, so a load can't undo what you just did.

use std::collections::HashSet;

use yapp_domain::MessageId;

#[derive(Default)]
pub(crate) struct IdSet {
    ids: HashSet<MessageId>,
    changes: u64,
}

/// Where a set stood when a load started.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Mark(u64);

impl IdSet {
    pub(crate) fn contains(&self, id: MessageId) -> bool {
        self.ids.contains(&id)
    }

    pub(crate) fn set(&mut self, id: MessageId, on: bool) {
        if on {
            self.ids.insert(id);
        } else {
            self.ids.remove(&id);
        }
        self.changes += 1;
    }

    /// Take before starting a load.
    pub(crate) fn mark(&self) -> Mark {
        Mark(self.changes)
    }

    /// Replace the ids with `loaded` if nothing changed since `mark`. Returns whether it
    /// did; if not, load again.
    pub(crate) fn apply_loaded(&mut self, mark: Mark, loaded: HashSet<MessageId>) -> bool {
        if mark != self.mark() {
            return false;
        }
        self.ids = loaded;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_load_replaces_the_ids_unless_you_acted_meanwhile() {
        let (a, b) = (MessageId::new(), MessageId::new());
        let mut set = IdSet::default();
        let mark = set.mark();
        assert!(set.apply_loaded(mark, HashSet::from([a])));
        assert!(set.contains(a));

        let mark = set.mark();
        set.set(b, true); // saved while the load was in flight
        assert!(!set.apply_loaded(mark, HashSet::from([a])), "stale");
        assert!(set.contains(b), "what you did stands");

        set.set(b, false);
        assert!(!set.contains(b));
    }
}
