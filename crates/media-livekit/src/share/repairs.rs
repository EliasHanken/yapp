//! Repair packets (FlexFEC) for a watched share, only while they're needed: they cost
//! the watcher's downlink 25 to 50% more, and most networks lose next to nothing.
//!
//! They start when more than [`ON_ABOVE`] of the share's packets were lost over the last
//! [`WINDOW`], or at once when its picture stalls ([`super::stall`]). They stop once loss
//! has stayed under [`QUIET_BELOW`] for [`OFF_AFTER`]: far apart, so a network that loses
//! around the threshold doesn't turn them on and off (docs/research/share-loss.md).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How far back loss is measured.
pub(crate) const WINDOW: Duration = Duration::from_secs(3);
/// More loss than this over [`WINDOW`] starts the repairs.
pub(crate) const ON_ABOVE: f64 = 0.02;
/// Loss under this counts as none, for stopping them.
pub(crate) const QUIET_BELOW: f64 = 0.005;
/// How long loss must stay under [`QUIET_BELOW`] before they stop.
pub(crate) const OFF_AFTER: Duration = Duration::from_secs(30);
/// The fewest packets a loss is measured over: a lost packet or two out of a handful (a
/// still screen sends few) says nothing about the network.
pub(crate) const LEAST_PACKETS: u64 = 50;

/// Whether a watched share gets repairs, from its packet totals at each check.
#[derive(Debug, Default)]
pub(crate) struct Repairs {
    on: bool,
    /// (when, packets expected, packets lost) at recent checks, oldest first: the oldest
    /// is the last one at least [`WINDOW`] ago, once there is one.
    seen: VecDeque<(Instant, u64, u64)>,
    /// Since when loss has been under [`QUIET_BELOW`], while on.
    quiet_since: Option<Instant>,
}

impl Repairs {
    /// The share's totals at `now`: packets received and lost so far. Returns the new
    /// setting (on or off) when it changes.
    pub(crate) fn check(&mut self, now: Instant, received: u64, lost: u64) -> Option<bool> {
        let expected = received.saturating_add(lost);
        let started_over = (self.seen.back()).is_some_and(|&(_, e, l)| expected < e || lost < l);
        if started_over {
            self.seen.clear();
        }
        self.seen.push_back((now, expected, lost));
        while self
            .seen
            .get(1)
            .is_some_and(|&(at, _, _)| now.duration_since(at) >= WINDOW)
        {
            self.seen.pop_front();
        }
        let loss = self.loss();
        if !self.on {
            return loss.is_some_and(|l| l > ON_ABOVE).then(|| self.turn_on());
        }
        // Too few packets to tell (a still screen): nothing to repair either.
        if loss.is_some_and(|l| l >= QUIET_BELOW) {
            self.quiet_since = None;
            return None;
        }
        let since = *self.quiet_since.get_or_insert(now);
        if now.duration_since(since) < OFF_AFTER {
            return None;
        }
        self.on = false;
        self.quiet_since = None;
        Some(false)
    }

    /// The share's picture stalled: repairs start at once. Returns `Some(true)` if they
    /// weren't on.
    pub(crate) fn stalled(&mut self) -> Option<bool> {
        if self.on {
            self.quiet_since = None;
            return None;
        }
        Some(self.turn_on())
    }

    fn turn_on(&mut self) -> bool {
        self.on = true;
        self.quiet_since = None;
        true
    }

    /// The share of packets lost over the window, if enough came to tell.
    fn loss(&self) -> Option<f64> {
        let (&(_, e0, l0), &(_, e1, l1)) = (self.seen.front()?, self.seen.back()?);
        let expected = e1 - e0;
        (expected >= LEAST_PACKETS).then(|| (l1 - l0) as f64 / expected as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(250);

    /// A share arriving at 100 packets a second, checked every 250 ms.
    struct Share {
        repairs: Repairs,
        now: Instant,
        received: u64,
        lost: u64,
    }

    impl Share {
        fn new() -> Self {
            Share {
                repairs: Repairs::default(),
                now: Instant::now(),
                received: 0,
                lost: 0,
            }
        }

        /// `seconds` of checks with `loss` of the packets lost; returns each change, with
        /// the time since these checks began.
        fn run(&mut self, seconds: f64, loss: f64) -> Vec<(Duration, bool)> {
            let mut changes = Vec::new();
            let mut waited = Duration::ZERO;
            for _ in 0..(seconds * 4.0).round() as u32 {
                self.now += TICK;
                waited += TICK;
                let lost = (25.0 * loss).round() as u64;
                self.lost += lost;
                self.received += 25 - lost;
                if let Some(on) = self.repairs.check(self.now, self.received, self.lost) {
                    changes.push((waited, on));
                }
            }
            changes
        }
    }

    #[test]
    fn a_clean_network_never_gets_repairs() {
        let mut share = Share::new();
        assert_eq!(share.run(120.0, 0.0), []);
        assert_eq!(share.run(60.0, 0.01), [], "1% isn't enough");
    }

    #[test]
    fn loss_starts_them_within_a_second() {
        let mut share = Share::new();
        share.run(10.0, 0.0);
        // Over the 3 s window, 20% loss is past 2% by the second check.
        assert_eq!(share.run(5.0, 0.2), [(Duration::from_millis(500), true)]);
    }

    #[test]
    fn they_stop_after_thirty_quiet_seconds_and_not_before() {
        let mut share = Share::new();
        share.run(10.0, 0.0);
        share.run(5.0, 0.2);
        // The lossy checks leave the window 3 s in; quiet from there, off 30 s later.
        let changes = share.run(40.0, 0.0);
        assert_eq!(changes.len(), 1, "{changes:?}");
        let (after, on) = changes[0];
        assert!(!on);
        assert!(
            after >= OFF_AFTER && after <= OFF_AFTER + WINDOW + TICK,
            "{after:?}"
        );
    }

    #[test]
    fn loss_during_the_quiet_wait_starts_it_over() {
        let mut share = Share::new();
        share.run(5.0, 0.2);
        assert_eq!(share.run(20.0, 0.0), []);
        assert_eq!(share.run(1.0, 0.04), [], "still on");
        let changes = share.run(40.0, 0.0);
        let (after, on) = changes[0];
        assert!(!on && after >= OFF_AFTER, "a full 30 s again: {after:?}");
    }

    #[test]
    fn loss_around_the_threshold_doesnt_flap() {
        let mut share = Share::new();
        let mut changes = Vec::new();
        for _ in 0..60 {
            changes.extend(share.run(1.0, 0.04).into_iter().map(|(_, on)| on));
            changes.extend(share.run(1.0, 0.0).into_iter().map(|(_, on)| on));
        }
        assert_eq!(changes, [true], "on once, and it stays on");
    }

    #[test]
    fn a_stall_starts_them_at_once() {
        let mut share = Share::new();
        share.run(5.0, 0.0);
        assert_eq!(share.repairs.stalled(), Some(true));
        assert_eq!(share.repairs.stalled(), None, "already on");
        // And they stop like any others, once it's been quiet long enough.
        assert_eq!(share.run(31.0, 0.0).len(), 1);
    }

    #[test]
    fn a_still_screen_sending_nothing_counts_as_quiet() {
        let mut share = Share::new();
        share.run(5.0, 0.2);
        let mut changes = Vec::new();
        for _ in 0..(40 * 4) {
            share.now += TICK;
            if let Some(on) = share.repairs.check(share.now, share.received, share.lost) {
                changes.push(on);
            }
        }
        assert_eq!(changes, [false]);
    }

    #[test]
    fn a_stream_that_started_over_is_measured_afresh() {
        let mut share = Share::new();
        share.run(5.0, 0.0);
        // Resubscribed: its totals start from zero, with no loss.
        share.received = 0;
        share.lost = 0;
        assert_eq!(share.run(10.0, 0.0), []);
    }
}
