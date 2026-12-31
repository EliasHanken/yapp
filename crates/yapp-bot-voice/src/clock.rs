//! When the next 10 ms are due. A frame is sent a little before it's heard ([`AHEAD`]), so a
//! busy computer that is a moment late isn't heard to be.

use std::time::Duration;

use tokio::time::Instant;

use crate::sound::FRAME_TIME;

/// How long before it's heard a frame is sent.
pub(crate) const AHEAD: Duration = Duration::from_millis(50);

/// Counts from the first frame, not from the last: being a millisecond late each time never
/// adds up.
#[derive(Debug, Default)]
pub(crate) struct Clock {
    /// When the next frame is heard.
    due: Option<Instant>,
}

impl Clock {
    /// When to send the next frame.
    pub(crate) fn next(&self, now: Instant) -> Instant {
        self.due
            .and_then(|due| due.checked_sub(AHEAD))
            .unwrap_or(now)
    }

    /// A frame was sent. If it came too late to be heard on time, there was silence instead: the
    /// clock starts again from now, and what was missed isn't sent faster to catch up.
    pub(crate) fn sent(&mut self, now: Instant) {
        self.due = Some(self.due.map_or(now, |due| due.max(now)) + FRAME_TIME);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// When frames go out until `end`, on a computer that wakes up `late` for each.
    fn sends(clock: &mut Clock, from: Instant, end: Instant, late: Duration) -> Vec<Duration> {
        let (mut now, mut sent) = (from, Vec::new());
        loop {
            now = now.max(clock.next(now) + late);
            if now >= end {
                return sent;
            }
            clock.sent(now);
            sent.push(now - from);
        }
    }

    #[tokio::test]
    async fn a_frame_goes_out_every_10_ms_after_a_little_ahead() {
        let start = Instant::now();
        let sent = sends(
            &mut Clock::default(),
            start,
            start + 1000 * MS,
            Duration::ZERO,
        );
        assert_eq!(sent[..6], [Duration::ZERO; 6]);
        let after: Vec<_> = (1..100).map(|n| n * FRAME_TIME).collect();
        assert_eq!(sent[6..], after);
    }

    #[tokio::test]
    async fn being_late_each_time_never_adds_up() {
        let start = Instant::now();
        let minute = start + Duration::from_secs(60);
        let sent = sends(&mut Clock::default(), start, minute, 3 * MS);
        // The first ones aren't ahead of anything yet.
        assert!((6000..=6006).contains(&sent.len()), "{}", sent.len());
        assert!(
            sent[10..]
                .windows(2)
                .all(|two| two[1] - two[0] == FRAME_TIME)
        );
    }

    #[tokio::test]
    async fn after_a_long_stop_nothing_is_sent_faster_to_catch_up() {
        let start = Instant::now();
        let mut clock = Clock::default();
        sends(&mut clock, start, start + 100 * MS, Duration::ZERO);
        let back = start + Duration::from_secs(5);
        let sent = sends(&mut clock, back, back + 100 * MS, Duration::ZERO);
        assert_eq!(sent.len(), 6 + 9, "as at the start, not five seconds of it");
    }
}
