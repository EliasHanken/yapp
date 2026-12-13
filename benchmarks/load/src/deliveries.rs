//! Per-client delivery accounting: what one socket received, re-deliveries of the same
//! seq (allowed by the protocol during resume overlap) and double commits (one send
//! stored under two seqs: never allowed).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

pub struct Deliveries<C> {
    seen: HashMap<C, HashSet<i64>>,
    nonce_seq: HashMap<(C, u64), i64>,
    pub double_commits: HashSet<(C, u64)>,
    pub redeliveries: u64,
}

impl<C> Default for Deliveries<C> {
    fn default() -> Self {
        Deliveries {
            seen: HashMap::new(),
            nonce_seq: HashMap::new(),
            double_commits: HashSet::new(),
            redeliveries: 0,
        }
    }
}

impl<C: Hash + Eq + Copy> Deliveries<C> {
    /// Record a received message. Returns `true` the first time this seq is seen.
    pub fn record(&mut self, channel: C, seq: i64, nonce: Option<u64>) -> bool {
        if !self.seen.entry(channel).or_default().insert(seq) {
            self.redeliveries += 1;
            return false;
        }
        if let Some(n) = nonce
            && let Some(other) = self.nonce_seq.insert((channel, n), seq)
            && other != seq
        {
            self.double_commits.insert((channel, n));
        }
        true
    }

    /// Highest seq such that every seq from `from + 1` up to it was received.
    pub fn contiguous(&self, channel: C, from: i64) -> i64 {
        let mut cur = from;
        if let Some(seen) = self.seen.get(&channel) {
            while seen.contains(&(cur + 1)) {
                cur += 1;
            }
        }
        cur
    }

    /// How many of `wanted` seqs in `channel` were not received.
    pub fn missing(&self, channel: C, wanted: &HashSet<i64>) -> u64 {
        let have = self.seen.get(&channel);
        wanted
            .iter()
            .filter(|s| !have.is_some_and(|h| h.contains(s)))
            .count() as u64
    }
}
