//! Whether a direct connection still brings what the other side sends.
//!
//! The voice itself can't say: in a pause it sends next to nothing, and 400 ms may pass
//! between two packets. ICE takes seconds to notice. So each side sends a beat over the
//! connection every [`BEAT`], with or without sound, and a connection that brought none for
//! [`QUIET`] is taken for gone. What it brings otherwise doesn't matter.
//!
//! Only one that never brought any is given up ([`CONNECTING`]). On a busy computer or a poor
//! network the beats may come for a long time before they come steadily, and they still may.

use std::time::{Duration, Instant};

use tokio::time::{Interval, MissedTickBehavior};

/// How often each side says it's there.
const BEAT: Duration = Duration::from_millis(20);

/// Without a beat for this long, nothing is expected any more. Three lost in a row, or a
/// short stall of a wireless network, are still fine.
pub(super) const QUIET: Duration = Duration::from_millis(80);

/// Beats for this long without such a break make a connection that works. The jitter
/// buffer has filled by then, too.
const STEADY: Duration = Duration::from_millis(500);

/// Without a single beat by then none will come: two devices on one network find each other
/// within a second or two.
const CONNECTING: Duration = Duration::from_secs(20);

/// When to say it. Windows' timers are up to 16 ms late: counted from the last one instead,
/// beats would come every 31 ms there, and one that is lost would nearly be a break. None is
/// made up for after a stall.
pub(super) fn beats() -> Interval {
    let mut beats = tokio::time::interval(BEAT);
    beats.set_missed_tick_behavior(MissedTickBehavior::Skip);
    beats
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    Works,
    /// It doesn't work now: it went quiet, or beats came in time and were never steady.
    Quiet,
    /// The two don't reach each other.
    Unreached,
}

#[derive(Debug)]
pub(super) struct Pulse {
    begun: Instant,
    /// It was said how it stands, at least once.
    told: bool,
    steady_since: Option<Instant>,
    works: bool,
}

impl Pulse {
    pub(super) fn new(begun: Instant) -> Pulse {
        Pulse {
            begun,
            told: false,
            steady_since: None,
            works: false,
        }
    }

    /// How it stands `now`, if that changed; `last` is when the last beat came.
    pub(super) fn look(&mut self, now: Instant, last: Option<Instant>) -> Option<Turn> {
        let alive = last.is_some_and(|last| now.saturating_duration_since(last) < QUIET);
        if !alive {
            self.steady_since = None;
            return match std::mem::take(&mut self.works) {
                true => Some(Turn::Quiet),
                false => self.overdue(now, last),
            };
        }
        let since = *self.steady_since.get_or_insert(now);
        if self.works {
            return None;
        }
        if now.saturating_duration_since(since) < STEADY {
            return self.overdue(now, last);
        }
        self.works = true;
        self.told = true;
        Some(Turn::Works)
    }

    /// What to say, once, of a connection that should have worked by `now`.
    fn overdue(&mut self, now: Instant, last: Option<Instant>) -> Option<Turn> {
        if self.told || now.saturating_duration_since(self.begun) < CONNECTING {
            return None;
        }
        self.told = true;
        Some(match last {
            Some(_) => Turn::Quiet,
            None => Turn::Unreached,
        })
    }

    /// It was found to be no good elsewhere: it has to be steady anew. Whether it worked until
    /// now, as far as was said.
    pub(super) fn distrust(&mut self) -> bool {
        self.steady_since = None;
        std::mem::take(&mut self.works)
    }

    /// When to look again, at the latest, to notice in time that it went quiet.
    pub(super) fn look_by(&self, last: Option<Instant>) -> Option<Instant> {
        self.works.then_some(last? + QUIET)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// What it says, and when in ms, looked at each ms for `ms`, with beats at `beats`.
    fn says(ms: u32, beats: impl Fn(u32) -> bool) -> Vec<(u32, Turn)> {
        let start = Instant::now();
        let (mut pulse, mut last, mut said) = (Pulse::new(start), None, Vec::new());
        for at in 0..ms {
            let now = start + MS * at;
            if beats(at) {
                last = Some(now);
            }
            said.extend(pulse.look(now, last).map(|turn| (at, turn)));
        }
        said
    }

    /// When `beats` come in `ms`, in ms, by a clock that only looks every `step`.
    async fn come(beats: &mut Interval, step: Duration, ms: u32) -> Vec<u128> {
        let (start, mut said) = (tokio::time::Instant::now(), Vec::new());
        while start.elapsed() < MS * ms {
            tokio::select! {
                biased;
                _ = beats.tick() => said.push(start.elapsed().as_millis()),
                () = std::future::ready(()) => tokio::time::advance(step).await,
            }
        }
        said
    }

    #[tokio::test(start_paused = true)]
    async fn a_coarse_clock_keeps_the_beat() {
        let mut beats = beats();
        let said = come(&mut beats, Duration::from_micros(15_625), 1_000).await;
        assert!(said.len() >= 45, "{} in a second", said.len());
        // With any one of them lost, half of what a break takes is left.
        let longest = said.windows(3).map(|w| w[2] - w[0]).max().unwrap();
        assert!(longest <= 47, "{longest} ms: {said:?}");
        // After a stall it goes on, without a burst of those missed.
        tokio::time::advance(MS * 500).await;
        let said = come(&mut beats, MS, 100).await;
        assert!(said.len() <= 6, "{said:?}");
    }

    #[test]
    fn it_works_once_steady_and_is_quiet_80_ms_after_the_last_beat() {
        let said = says(2000, |ms| ms % 20 == 0 && ms <= 1000);
        assert_eq!(said, [(500, Turn::Works), (1080, Turn::Quiet)]);
    }

    #[test]
    fn it_never_works_without_beats() {
        assert_eq!(says(5000, |_| false), []);
        // Nor with a few now and then.
        assert_eq!(says(5000, |ms| ms % 200 == 0), []);
    }

    #[test]
    fn only_one_that_never_brought_a_beat_is_given_up() {
        assert_eq!(says(60_000, |_| false), [(20_000, Turn::Unreached)]);
        // Two in three are too late, as on a computer that is very busy: it goes on, and
        // works once they're steady.
        let busy = |ms| ms < 30_000 && ms % 300 >= 100;
        let said = says(60_000, |ms| ms % 20 == 0 && !busy(ms));
        assert_eq!(said, [(20_000, Turn::Quiet), (30_500, Turn::Works)]);
        // One that worked is never late.
        let said = says(60_000, |ms| ms % 20 == 0 && ms <= 1000);
        assert_eq!(said, [(500, Turn::Works), (1080, Turn::Quiet)]);
    }

    #[test]
    fn three_beats_lost_in_a_row_are_fine() {
        let lost = |ms| (1020..=1060).contains(&ms);
        let said = says(2000, |ms| ms % 20 == 0 && !lost(ms));
        assert_eq!(said, [(500, Turn::Works)]);
    }

    #[test]
    fn it_comes_back_only_once_steady_again() {
        let away = |ms| (1000..1500).contains(&ms);
        let said = says(3000, |ms| ms % 20 == 0 && !away(ms));
        assert_eq!(
            said,
            [(500, Turn::Works), (1060, Turn::Quiet), (2000, Turn::Works)]
        );
    }

    #[test]
    fn it_says_when_to_look_only_while_it_works() {
        let now = Instant::now();
        let mut pulse = Pulse::new(now);
        assert_eq!(pulse.look_by(Some(now)), None);
        pulse.works = true;
        assert_eq!(pulse.look_by(Some(now)), Some(now + QUIET));
    }
}
