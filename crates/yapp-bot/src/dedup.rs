//! Delivery ids already handled. Delivery is at least once (ADR-0016 section 6): a retry,
//! or an event re-sent after a reconnect, carries the same `delivery_id`, and a bot must
//! not act on it twice. Ids are remembered for at least ten minutes (the ADR's floor),
//! and at most [`Seen::MAX`] of them, so memory stays bounded whatever arrives.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use yapp_domain::DeliveryId;

/// Delivery ids seen recently.
#[derive(Debug)]
pub struct Seen {
    keep: Duration,
    order: VecDeque<(Instant, DeliveryId)>,
    ids: HashSet<DeliveryId>,
}

impl Default for Seen {
    fn default() -> Self {
        Seen::new(Seen::KEEP)
    }
}

impl Seen {
    /// How long an id is remembered: ten minutes, as the ADR asks.
    pub const KEEP: Duration = Duration::from_secs(10 * 60);
    /// The most ids remembered; past it, the oldest are forgotten early.
    pub const MAX: usize = 100_000;

    /// Remember ids for `keep`.
    pub fn new(keep: Duration) -> Seen {
        Seen {
            keep,
            order: VecDeque::new(),
            ids: HashSet::new(),
        }
    }

    /// `true` the first time `id` is offered, `false` while it's remembered.
    pub fn first_time(&mut self, id: DeliveryId, now: Instant) -> bool {
        self.expire(now);
        if !self.ids.insert(id) {
            return false;
        }
        self.order.push_back((now, id));
        if self.order.len() > Self::MAX
            && let Some((_, oldest)) = self.order.pop_front()
        {
            self.ids.remove(&oldest);
        }
        true
    }

    /// Forget `id`, so it's handled when it comes again: its handler failed, and the
    /// retry should run it.
    pub fn forget(&mut self, id: DeliveryId) {
        if self.ids.remove(&id) {
            self.order.retain(|(_, i)| *i != id);
        }
    }

    fn expire(&mut self, now: Instant) {
        while let Some((at, id)) = self.order.front().copied() {
            if now.duration_since(at) < self.keep {
                break;
            }
            self.order.pop_front();
            self.ids.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_counts_once_while_remembered_and_again_after() {
        let mut seen = Seen::new(Duration::from_secs(600));
        let id = DeliveryId::new();
        let t0 = Instant::now();
        assert!(seen.first_time(id, t0));
        assert!(!seen.first_time(id, t0 + Duration::from_secs(599)));
        assert!(seen.first_time(id, t0 + Duration::from_secs(600)));
    }

    #[test]
    fn a_forgotten_id_is_handled_again() {
        let mut seen = Seen::default();
        let id = DeliveryId::new();
        let now = Instant::now();
        assert!(seen.first_time(id, now));
        seen.forget(id);
        assert!(seen.first_time(id, now));
    }
}
