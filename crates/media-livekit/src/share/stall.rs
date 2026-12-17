//! A watched share whose picture stopped while its packets still arrive: a packet lost
//! for good, so nothing decodes until the next keyframe. libwebrtc asks the sharer for
//! one only after about 3 s of that, so the watcher asks sooner: after [`STALLED_AFTER`]
//! without a frame, at most once every [`ASK_GAP`] (docs/research/share-loss.md).
//!
//! A share that only stopped changing (a still screen) sends next to nothing, so it
//! isn't stalled: it's packets arriving with nothing decoded that is.

use std::time::{Duration, Instant};

/// How often a watched share is checked.
pub(crate) const CHECK_EVERY: Duration = Duration::from_millis(250);
/// How long a picture may stop, while packets arrive, before a keyframe is asked for.
pub(crate) const STALLED_AFTER: Duration = Duration::from_secs(1);
/// The least time between two asks: a keyframe is the share's biggest frame, and on a
/// lossy network it takes a while to arrive whole.
pub(crate) const ASK_GAP: Duration = Duration::from_secs(2);

/// A watched share's totals at a check, as libwebrtc counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Totals {
    pub(crate) frames_decoded: u64,
    pub(crate) bytes_received: u64,
    pub(crate) packets_received: u64,
    /// Expected less received: a retransmission or late packet makes it go down.
    pub(crate) packets_lost: i64,
}

/// Whether a watched share is stalled, from its totals at each check.
#[derive(Debug, Default)]
pub(crate) struct Stall {
    last: Option<Totals>,
    /// When a frame last decoded (or the watch began, or the stream started over).
    moving_since: Option<Instant>,
    asked_at: Option<Instant>,
}

impl Stall {
    /// The share's totals at `now`. Returns whether to ask for a keyframe now.
    pub(crate) fn check(&mut self, now: Instant, totals: Totals) -> bool {
        let Some(was) = self.last.replace(totals) else {
            self.moving_since = Some(now);
            return false;
        };
        let started_over = totals.frames_decoded < was.frames_decoded
            || totals.bytes_received < was.bytes_received;
        if started_over || totals.frames_decoded > was.frames_decoded {
            self.moving_since = Some(now);
            return false;
        }
        let arriving = totals.bytes_received > was.bytes_received;
        let stalled = self
            .moving_since
            .is_some_and(|since| now.duration_since(since) >= STALLED_AFTER);
        let may_ask = self
            .asked_at
            .is_none_or(|at| now.duration_since(at) >= ASK_GAP);
        let ask = arriving && stalled && may_ask;
        if ask {
            self.asked_at = Some(now);
        }
        ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn totals(frames_decoded: u64, bytes_received: u64) -> Totals {
        Totals {
            frames_decoded,
            bytes_received,
            packets_received: 0,
            packets_lost: 0,
        }
    }

    /// Checks `stall` every [`CHECK_EVERY`] from `start`, with `each` the totals at each
    /// check; returns the checks (counted from 0) that asked for a keyframe.
    fn asks(stall: &mut Stall, start: Instant, each: &[Totals]) -> Vec<usize> {
        (each.iter().enumerate())
            .filter(|(i, t)| stall.check(start + CHECK_EVERY * *i as u32, **t))
            .map(|(i, _)| i)
            .collect()
    }

    #[test]
    fn a_picture_that_stops_while_packets_arrive_asks_for_a_keyframe_after_a_second() {
        let mut stall = Stall::default();
        // Decoding, then from check 2 on only bytes: 1 s after the last frame is check 6.
        let each: Vec<Totals> = (0..8)
            .map(|i| totals(10 + i.min(2), 1_000 * (i + 1)))
            .collect();
        assert_eq!(asks(&mut stall, Instant::now(), &each), [6]);
    }

    #[test]
    fn a_still_picture_sending_nothing_isnt_stalled() {
        let mut stall = Stall::default();
        let each = vec![totals(10, 5_000); 20];
        assert_eq!(asks(&mut stall, Instant::now(), &each), Vec::<usize>::new());
    }

    #[test]
    fn a_share_that_stays_stalled_asks_again_at_most_every_two_seconds() {
        let mut stall = Stall::default();
        let each: Vec<Totals> = (0..30).map(|i| totals(10, 1_000 * (i + 1))).collect();
        // From the first check: stalled at 1 s (check 4), then every 2 s (8 checks).
        assert_eq!(asks(&mut stall, Instant::now(), &each), [4, 12, 20, 28]);
    }

    #[test]
    fn frames_decoding_again_end_the_stall() {
        let mut stall = Stall::default();
        let start = Instant::now();
        let mut each: Vec<Totals> = (0..5).map(|i| totals(10, 1_000 * (i + 1))).collect();
        // The keyframe came: decoding again, then stalled once more.
        each.extend((5..14).map(|i| totals(11, 1_000 * (i + 1))));
        // Asked at check 4; check 5 decoded, so stalled again from there: 1 s is check 9,
        // but the last ask was only 1.25 s before; 2 s after it is check 12.
        assert_eq!(asks(&mut stall, start, &each), [4, 12]);
    }

    #[test]
    fn a_stream_that_started_over_gets_a_second_before_it_counts_as_stalled() {
        let mut stall = Stall::default();
        let mut each: Vec<Totals> = (0..3).map(|i| totals(100 + i, 50_000 + i)).collect();
        // Resubscribed: totals from zero, nothing decoded yet but bytes arriving.
        each.extend((3..9).map(|i| totals(0, 1_000 * i)));
        assert_eq!(asks(&mut stall, Instant::now(), &each), [7]);
    }
}
