//! What you picked lately in the composer's lists, newest first, so it ranks higher
//! next time. In memory only for now (keeping it across restarts can come later).

use std::collections::VecDeque;

use super::action::ActionKey;

/// Recent picks, newest first, at most `cap` of them.
#[derive(Debug, Clone)]
pub struct Recents {
    cap: usize,
    keys: VecDeque<ActionKey>,
}

impl Default for Recents {
    fn default() -> Self {
        Recents::new(Recents::DEFAULT_CAP)
    }
}

impl Recents {
    /// How many picks are remembered by default.
    pub const DEFAULT_CAP: usize = 20;

    pub fn new(cap: usize) -> Self {
        Recents {
            cap,
            keys: VecDeque::with_capacity(cap),
        }
    }

    /// `key` was just picked: it becomes the newest, and the oldest past the cap goes.
    pub fn note(&mut self, key: ActionKey) {
        self.keys.retain(|k| *k != key);
        self.keys.push_front(key);
        self.keys.truncate(self.cap);
    }

    /// How recent `key` is: 0 for the newest pick, `None` if it isn't recent.
    pub fn rank(&self, key: &ActionKey) -> Option<usize> {
        self.keys.iter().position(|k| k == key)
    }

    /// The recent picks, newest first.
    pub fn iter(&self) -> impl Iterator<Item = &ActionKey> {
        self.keys.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: &str) -> ActionKey {
        ActionKey::new("t", id)
    }

    #[test]
    fn the_newest_pick_comes_first_and_a_repeat_moves_up() {
        let mut recents = Recents::new(5);
        recents.note(key("a"));
        recents.note(key("b"));
        recents.note(key("a"));
        let order: Vec<&str> = recents.iter().map(ActionKey::as_str).collect();
        assert_eq!(order, ["t:a", "t:b"], "no duplicates");
        assert_eq!(recents.rank(&key("a")), Some(0));
        assert_eq!(recents.rank(&key("b")), Some(1));
        assert_eq!(recents.rank(&key("c")), None);
    }

    #[test]
    fn the_oldest_goes_past_the_cap() {
        let mut recents = Recents::new(2);
        for id in ["a", "b", "c"] {
            recents.note(key(id));
        }
        assert_eq!(recents.iter().count(), 2);
        assert_eq!(recents.rank(&key("a")), None);
        assert_eq!(recents.rank(&key("c")), Some(0));
    }
}
