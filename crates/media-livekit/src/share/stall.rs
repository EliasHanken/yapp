//! A watched share whose picture stopped while its packets still arrive: a packet lost
//! for good, so nothing decodes until the next keyframe. libwebrtc asks the sharer for
//! one only after about 3 s of that, so the watcher asks sooner: after [`STALLED_AFTER`]
//! without a frame, at most once every [`ASK_GAP`] (docs/research/share-loss.md).
//!
//! A share that only stopped changing (a still screen) sends next to nothing, so it
//! isn't stalled: it's packets arriving with nothing decoded that is.
//!
//! Nor is one whose next picture is only slow to arrive: a keyframe is large, and over a
//! slow line, or to a busy computer, it takes seconds. Asking for another throws away what
//! came of it and starts again, so the picture might never come. So it's a stall only while
//! a packet is missing, and after asking, only once another one is.
//!
//! What was asked for can get lost too, so after [`LONG_WAIT`] of packets without a frame it
//! asks all the same. Each time it waits twice as long, or a picture that takes longer than
//! that would be cut off for good.

use std::time::{Duration, Instant};

/// How often a watched share is checked.
pub(crate) const CHECK_EVERY: Duration = Duration::from_millis(250);
/// How long a picture may stop, while packets arrive, before a keyframe is asked for.
pub(crate) const STALLED_AFTER: Duration = Duration::from_secs(1);
/// The least time between two asks: a keyframe is the share's biggest frame, and on a
/// lossy network it takes a while to arrive whole.
pub(crate) const ASK_GAP: Duration = Duration::from_secs(2);

/// How long packets may arrive with nothing decoded, and none of them missing, before a
/// keyframe is asked for all the same: far longer than one took on the slowest line tried.
pub(crate) const LONG_WAIT: Duration = Duration::from_secs(15);

/// A watched share's totals at a check, as libwebrtc counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Totals {
    pub(crate) frames_decoded: u64,
    pub(crate) bytes_received: u64,
    pub(crate) packets_received: u64,
    /// Expected less received: a retransmission or late packet makes it go down.
    pub(crate) packets_lost: i64,
}

/// Why a keyframe is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    /// A packet is missing.
    Missing,
    /// None is, and still no frame came for long.
    LongWait,
}

/// Whether a watched share is stalled, from its totals at each check.
#[derive(Debug, Default)]
pub(crate) struct Stall {
    last: Option<Totals>,
    /// When a frame last decoded (or the watch began, or the stream started over).
    moving_since: Option<Instant>,
    asked_at: Option<Instant>,
    /// The fewest packets that were lost at a check since a frame last decoded, or since a
    /// keyframe was asked for: more than this, and one is missing since.
    fewest_lost: i64,
    /// Since when packets have arrived without a frame, or since the last ask.
    waiting_since: Option<Instant>,
    /// How often in a row it asked with no packet missing.
    long_waits: u32,
}

impl Stall {
    /// The share's totals at `now`. Returns why to ask for a keyframe now, if it should.
    pub(crate) fn check(&mut self, now: Instant, totals: Totals) -> Option<Ask> {
        let Some(was) = self.last.replace(totals) else {
            self.moving_since = Some(now);
            self.fewest_lost = totals.packets_lost;
            return None;
        };
        let started_over = totals.frames_decoded < was.frames_decoded
            || totals.bytes_received < was.bytes_received;
        if started_over || totals.frames_decoded > was.frames_decoded {
            self.moving_since = Some(now);
            // A packet lost since the check before may be one the next frame needs.
            let before = if started_over { 0 } else { was.packets_lost };
            self.fewest_lost = totals.packets_lost.min(before);
            (self.waiting_since, self.long_waits) = (None, 0);
            return None;
        }
        self.fewest_lost = self.fewest_lost.min(totals.packets_lost);
        let missing = totals.packets_lost > self.fewest_lost;
        if totals.bytes_received <= was.bytes_received {
            return None;
        }
        let waiting = now.duration_since(*self.waiting_since.get_or_insert(now));
        let stalled = self
            .moving_since
            .is_some_and(|since| now.duration_since(since) >= STALLED_AFTER);
        let may_ask = self
            .asked_at
            .is_none_or(|at| now.duration_since(at) >= ASK_GAP);
        let ask = if missing && stalled && may_ask {
            Ask::Missing
        } else if waiting >= LONG_WAIT * (1 << self.long_waits.min(4)) {
            self.long_waits += 1;
            Ask::LongWait
        } else {
            return None;
        };
        self.asked_at = Some(now);
        self.waiting_since = Some(now);
        self.fewest_lost = totals.packets_lost;
        Some(ask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn totals(frames_decoded: u64, bytes_received: u64, packets_lost: i64) -> Totals {
        Totals {
            frames_decoded,
            bytes_received,
            packets_received: 0,
            packets_lost,
        }
    }

    /// Checks `stall` every [`CHECK_EVERY`] from `start`, with `each` the totals at each
    /// check; returns the checks (counted from 0) that asked for a keyframe.
    fn asks(stall: &mut Stall, start: Instant, each: &[Totals]) -> Vec<usize> {
        (each.iter().enumerate())
            .filter(|(i, t)| (stall.check(start + CHECK_EVERY * *i as u32, **t)).is_some())
            .map(|(i, _)| i)
            .collect()
    }

    #[test]
    fn a_picture_that_stops_for_a_lost_packet_asks_for_a_keyframe_after_a_second() {
        let mut stall = Stall::default();
        // Decoding, then from check 2 on only bytes, a packet missing from check 3: 1 s
        // after the last frame is check 6.
        let each: Vec<Totals> = (0..8)
            .map(|i| totals(10 + i.min(2), 1_000 * (i + 1), i64::from(i > 2)))
            .collect();
        assert_eq!(asks(&mut stall, Instant::now(), &each), [6]);
    }

    #[test]
    fn a_large_picture_still_on_its_way_over_a_slow_line_isnt_stalled() {
        let mut stall = Stall::default();
        // 5 s of packets, none missing (two were lost earlier, for good), nothing decoded.
        let each: Vec<Totals> = (0..20).map(|i| totals(0, 18_000 * (i + 1), 2)).collect();
        assert_eq!(asks(&mut stall, Instant::now(), &each), Vec::<usize>::new());
    }

    #[test]
    fn a_lost_packet_that_came_after_all_isnt_a_stall() {
        let mut stall = Stall::default();
        // Missing at checks 1 to 3, sent again by check 4.
        let each: Vec<Totals> = (0..20)
            .map(|i| totals(10, 1_000 * (i + 1), i64::from((1..4).contains(&i))))
            .collect();
        assert_eq!(asks(&mut stall, Instant::now(), &each), Vec::<usize>::new());
    }

    #[test]
    fn a_packet_lost_after_others_came_late_is_still_missed() {
        let mut stall = Stall::default();
        // Five missing at first all come by check 2; two more are lost for good at check 3.
        let lost = [5, 5, 0, 2, 2, 2, 2];
        let each: Vec<Totals> = (0..)
            .zip(lost)
            .map(|(i, l)| totals(10, 1_000 * (i + 1), l))
            .collect();
        assert_eq!(asks(&mut stall, Instant::now(), &each), [4]);
    }

    #[test]
    fn a_packet_lost_just_as_the_last_picture_was_decoded_counts() {
        let mut stall = Stall::default();
        // Check 1 sees both a new picture and the packet the next one misses.
        let each: Vec<Totals> = (0..7)
            .map(|i| totals(10 + i.min(1), 1_000 * (i + 1), i.min(1) as i64))
            .collect();
        assert_eq!(asks(&mut stall, Instant::now(), &each), [5]);
    }

    #[test]
    fn a_still_picture_sending_nothing_isnt_stalled() {
        let mut stall = Stall::default();
        let mut each = vec![totals(10, 5_000, 1); 20];
        each[0].packets_lost = 0;
        assert_eq!(asks(&mut stall, Instant::now(), &each), Vec::<usize>::new());
    }

    #[test]
    fn a_share_that_keeps_losing_packets_asks_again_at_most_every_two_seconds() {
        let mut stall = Stall::default();
        let each: Vec<Totals> = (0..30)
            .map(|i| totals(10, 1_000 * (i + 1), i as i64))
            .collect();
        // From the first check: stalled at 1 s (check 4), then every 2 s (8 checks).
        assert_eq!(asks(&mut stall, Instant::now(), &each), [4, 12, 20, 28]);
    }

    #[test]
    fn a_keyframe_asked_for_is_left_to_arrive_while_nothing_more_is_lost() {
        let mut stall = Stall::default();
        // One packet lost at check 1, asked for at check 4, then 6 s of packets, all there.
        let each: Vec<Totals> = (0..30)
            .map(|i| totals(10, 1_000 * (i + 1), i.min(1) as i64))
            .collect();
        assert_eq!(asks(&mut stall, Instant::now(), &each), [4]);
    }

    #[test]
    fn with_nothing_lost_and_no_picture_for_long_it_asks_all_the_same() {
        let mut stall = Stall::default();
        // One packet lost at check 1, asked for at check 4, and the ask itself is lost:
        // 90 s of packets, all there, and nothing decodes.
        let each: Vec<Totals> = (0..360)
            .map(|i| totals(10, 1_000 * (i + 1), i.min(1) as i64))
            .collect();
        // 15 s after that ask, then 30 s after that one.
        let (first, second) = (4 + 15 * 4, 4 + (15 + 30) * 4);
        assert_eq!(asks(&mut stall, Instant::now(), &each), [4, first, second]);
    }

    #[test]
    fn a_picture_that_takes_20_s_is_cut_off_once_at_most() {
        let mut stall = Stall::default();
        let (mut whole_after, mut asked, start) = (80, 0, Instant::now());
        for i in 0..400_u32 {
            let decoded = u64::from(i >= whole_after);
            let now = start + CHECK_EVERY * i;
            let ask = stall.check(now, totals(decoded, 1_000 * (u64::from(i) + 1), 0));
            if ask == Some(Ask::LongWait) {
                asked += 1;
                // It starts anew.
                whole_after = i + 80;
            }
            if decoded == 1 {
                break;
            }
        }
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_still_picture_that_changes_after_a_minute_isnt_taken_for_a_long_wait() {
        let mut stall = Stall::default();
        // Nothing sent for a minute, then packets of the next picture, decoded a check later.
        let mut each = vec![totals(10, 5_000, 0); 240];
        each.extend([totals(10, 6_000, 0), totals(11, 7_000, 0)]);
        assert_eq!(asks(&mut stall, Instant::now(), &each), Vec::<usize>::new());
    }

    #[test]
    fn frames_decoding_again_end_the_stall() {
        let mut stall = Stall::default();
        // The keyframe came at check 5: decoding again, then stalled once more.
        let each: Vec<Totals> = (0..14)
            .map(|i| totals(10 + u64::from(i > 4), 1_000 * (i + 1), i as i64))
            .collect();
        // Asked at check 4; check 5 decoded, so stalled again from there: 1 s is check 9,
        // but the last ask was only 1.25 s before; 2 s after it is check 12.
        assert_eq!(asks(&mut stall, Instant::now(), &each), [4, 12]);
    }

    #[test]
    fn a_stream_that_started_over_gets_a_second_before_it_counts_as_stalled() {
        let mut stall = Stall::default();
        let mut each: Vec<Totals> = (0..3).map(|i| totals(100 + i, 50_000 + i, 40)).collect();
        // Resubscribed: totals from zero, a packet already missing, nothing decoded yet.
        each.extend((3..9).map(|i| totals(0, 1_000 * i, 1)));
        assert_eq!(asks(&mut stall, Instant::now(), &each), [7]);
    }
}
