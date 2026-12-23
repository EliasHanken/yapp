//! Whether a direct connection still brings what the other side sends.
//!
//! The voice itself can't say: in a pause it sends next to nothing, and 400 ms may pass
//! between two packets. ICE takes seconds to notice. So each side sends a beat over the
//! connection every [`BEAT`], with or without sound, and a connection that brought none for
//! [`QUIET`] is taken for gone. What it brings otherwise doesn't matter.

use std::time::{Duration, Instant};

/// How often each side says it's there.
pub(super) const BEAT: Duration = Duration::from_millis(20);

/// Without a beat for this long, nothing is expected any more. Three lost in a row, or a
/// short stall of a wireless network, are still fine.
const QUIET: Duration = Duration::from_millis(80);

/// Beats for this long without such a break make a connection that works. The jitter
/// buffer has filled by then, too.
const STEADY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    Works,
    Quiet,
}

#[derive(Debug, Default)]
pub(super) struct Pulse {
    steady_since: Option<Instant>,
    works: bool,
}

impl Pulse {
    /// How it stands `now`, if that changed; `last` is when the last beat came.
    pub(super) fn look(&mut self, now: Instant, last: Option<Instant>) -> Option<Turn> {
        let alive = last.is_some_and(|last| now.saturating_duration_since(last) < QUIET);
        if !alive {
            self.steady_since = None;
            return std::mem::take(&mut self.works).then_some(Turn::Quiet);
        }
        let since = *self.steady_since.get_or_insert(now);
        if self.works || now.saturating_duration_since(since) < STEADY {
            return None;
        }
        self.works = true;
        Some(Turn::Works)
    }

    /// Something else than the beats says it's no good: it has to be steady anew.
    pub(super) fn distrust(&mut self) {
        *self = Pulse::default();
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
        let (mut pulse, mut last, mut said) = (Pulse::default(), None, Vec::new());
        for at in 0..ms {
            let now = start + MS * at;
            if beats(at) {
                last = Some(now);
            }
            said.extend(pulse.look(now, last).map(|turn| (at, turn)));
        }
        said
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
        let mut pulse = Pulse::default();
        assert_eq!(pulse.look_by(Some(now)), None);
        pulse.works = true;
        assert_eq!(pulse.look_by(Some(now)), Some(now + QUIET));
    }
}
