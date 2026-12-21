//! A map that forgets: entries older than its time to live go, and past its capacity
//! the oldest go first. What `app dev` remembers about replays (interactions waiting
//! for an answer, stand-in messages, acks to keep back) stays small however long it
//! runs.

use std::borrow::Borrow;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::time::{Duration, Instant};

/// How long a replay's traces are kept, and how many at most.
pub const TTL: Duration = Duration::from_secs(10 * 60);
pub const CAPACITY: usize = 1_000;

#[derive(Debug)]
pub struct Recent<K, V> {
    /// Each value with the number of its putting-in and when.
    entries: HashMap<K, (u64, Instant, V)>,
    /// Keys in the order they were put in; a pair whose number isn't its key's any
    /// more is stale, and skipped.
    order: VecDeque<(u64, Instant, K)>,
    next: u64,
    ttl: Duration,
    capacity: usize,
}

impl<K: Eq + Hash + Clone, V> Default for Recent<K, V> {
    fn default() -> Self {
        Recent::new(TTL, CAPACITY)
    }
}

impl<K: Eq + Hash + Clone, V> Recent<K, V> {
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Recent {
            entries: HashMap::new(),
            order: VecDeque::new(),
            next: 0,
            ttl,
            capacity: capacity.max(1),
        }
    }

    pub fn insert(&mut self, key: K, value: V) {
        self.insert_at(key, value, Instant::now());
    }

    fn insert_at(&mut self, key: K, value: V, now: Instant) {
        self.next += 1;
        self.entries.insert(key.clone(), (self.next, now, value));
        self.order.push_back((self.next, now, key));
        self.prune(now);
    }

    pub fn get<Q: Eq + Hash + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.entries.get(key).map(|(_, _, v)| v)
    }

    pub fn get_mut<Q: Eq + Hash + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        self.entries.get_mut(key).map(|(_, _, v)| v)
    }

    pub fn remove<Q: Eq + Hash + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        self.entries.remove(key).map(|(_, _, v)| v)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Drop what's too old, then the oldest until it fits.
    fn prune(&mut self, now: Instant) {
        while let Some((n, at, key)) = self.order.front() {
            let current = self.entries.get(key).is_some_and(|(m, _, _)| m == n);
            let expired = now.duration_since(*at) > self.ttl;
            let over = self.entries.len() > self.capacity;
            if current && !expired && !over {
                break;
            }
            if current {
                self.entries.remove(key);
            }
            self.order.pop_front();
        }
        // Keys put in again leave stale pairs behind a fresh front: sweep them out.
        if self.order.len() > 2 * self.capacity {
            let entries = &self.entries;
            self.order
                .retain(|(n, _, key)| entries.get(key).is_some_and(|(m, _, _)| m == n));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn past_its_capacity_the_oldest_go_first() {
        let mut r = Recent::new(TTL, 3);
        for i in 0..5 {
            r.insert(i, i * 10);
        }
        assert_eq!(r.len(), 3);
        assert_eq!(r.get(&0), None);
        assert_eq!(r.get(&1), None);
        assert_eq!(r.get(&4), Some(&40));
    }

    #[test]
    fn old_entries_are_forgotten() {
        let mut r = Recent::new(Duration::from_secs(60), 100);
        let start = Instant::now();
        r.insert_at("old", 1, start);
        r.insert_at("new", 2, start + Duration::from_secs(61));
        assert_eq!(r.get(&"old"), None);
        assert_eq!(r.get(&"new"), Some(&2));
    }

    #[test]
    fn putting_a_key_again_renews_it_and_removing_forgets_it() {
        let mut r = Recent::new(TTL, 2);
        r.insert("a", 1);
        r.insert("b", 2);
        r.insert("a", 3);
        r.insert("c", 4);
        assert_eq!((r.get(&"a"), r.get(&"b")), (Some(&3), None));
        *r.get_mut(&"c").unwrap() = 5;
        assert_eq!(r.remove(&"c"), Some(5));
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn the_queue_of_keys_stays_bounded_too() {
        let mut r = Recent::new(TTL, 2);
        r.insert("first", 0);
        for _ in 0..10_000 {
            r.insert("same", 0);
        }
        assert!(r.order.len() <= 5, "{}", r.order.len());
        assert_eq!(r.get(&"first"), Some(&0));
    }
}
