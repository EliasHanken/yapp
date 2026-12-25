//! Who is being taken out of a room, and from when on passes into it are good again. A
//! pass made while someone is being taken out would be voided with the old ones, or its
//! holder taken out in their place.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

use crate::media::Occupant;

#[derive(Debug, Default)]
pub(super) struct Removals {
    all: Mutex<HashMap<Occupant, Removal>>,
    /// One is over.
    over: Notify,
}

#[derive(Debug, Default)]
struct Removal {
    /// Passes from before this second (Unix time) are void.
    void_before: i64,
    /// How many are under way.
    under_way: usize,
}

impl Removals {
    /// `who` is being taken out, until what this returns is dropped. `now` is in seconds, as
    /// everywhere here.
    pub(super) fn begin(&self, who: &Occupant, now: i64) -> UnderWay<'_> {
        let mut all = self.all();
        all.retain(|_, removal| removal.under_way > 0 || removal.void_before > now);
        all.entry(who.clone()).or_default().under_way += 1;
        UnderWay {
            removals: self,
            who: who.clone(),
        }
    }

    /// Returns once nobody is taking `who` out.
    pub(super) async fn over(&self, who: &Occupant) {
        loop {
            // Listening before looking, so that none is missed in between.
            let over = self.over.notified();
            tokio::pin!(over);
            over.as_mut().enable();
            if self.all().get(who).is_none_or(|r| r.under_way == 0) {
                return;
            }
            over.await;
        }
    }

    /// The first second from which on `who`'s passes are good.
    pub(super) fn passes_from(&self, who: &Occupant, now: i64) -> i64 {
        let void_before = self.all().get(who).map(|r| r.void_before);
        void_before.map_or(now, |before| before.max(now))
    }

    fn all(&self) -> MutexGuard<'_, HashMap<Occupant, Removal>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Someone being taken out ([`Removals::begin`]).
pub(super) struct UnderWay<'a> {
    removals: &'a Removals,
    who: Occupant,
}

impl UnderWay<'_> {
    /// Before which second passes are void from now on: all there are, those of this very
    /// second and those made good for a later one after an earlier removal included.
    pub(super) fn void_before(&self, now: i64) -> i64 {
        let mut all = self.removals.all();
        let removal = all.entry(self.who.clone()).or_default();
        removal.void_before = removal.void_before.max(now) + 1;
        removal.void_before
    }
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        if let Some(removal) = self.removals.all().get_mut(&self.who) {
            removal.under_way -= 1;
        }
        self.removals.over.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use futures_util::FutureExt as _;

    fn bob() -> Occupant {
        Occupant {
            room: "room".into(),
            identity: "bob".into(),
        }
    }

    /// Every pass from before a removal is void after it, however quickly they follow each
    /// other, and the next one is good at once.
    #[test]
    fn no_pass_from_before_a_removal_is_good_after_it() {
        let removals = Removals::default();
        let mut pass = removals.passes_from(&bob(), 100);
        assert_eq!(pass, 100, "nobody was taken out");
        for _ in 0..3 {
            let void_before = removals.begin(&bob(), 100).void_before(100);
            assert!(pass < void_before, "{pass} {void_before}");
            pass = removals.passes_from(&bob(), 100);
            assert!(pass >= void_before, "{pass} {void_before}");
        }
        assert_eq!(removals.passes_from(&bob(), 200), 200);
        let alice = Occupant {
            identity: "alice".into(),
            ..bob()
        };
        assert_eq!(removals.passes_from(&alice, 100), 100, "bob's alone");
    }

    #[test]
    fn those_long_out_are_forgotten() {
        let removals = Removals::default();
        removals.begin(&bob(), 100).void_before(100);
        let alice = Occupant {
            identity: "alice".into(),
            ..bob()
        };
        drop(removals.begin(&alice, 101));
        assert!(!removals.all().contains_key(&bob()));
    }

    #[tokio::test]
    async fn it_is_over_when_all_are() {
        let (removals, bob) = (Removals::default(), bob());
        removals.over(&bob).await;
        let (one, other) = (removals.begin(&bob, 1), removals.begin(&bob, 1));
        let over = removals.over(&bob);
        tokio::pin!(over);
        for removal in [one, other] {
            assert!(over.as_mut().now_or_never().is_none(), "one is under way");
            drop(removal);
        }
        over.await;
    }
}
