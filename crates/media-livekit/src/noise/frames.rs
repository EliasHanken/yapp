//! How Strong's frames went in a call: counted on the audio thread as DFN3's hand-over
//! ([`super::offload`]) reports each, read by the call for its diagnostics, and
//! summarised in the log while results come back late (issue #114).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::offload::{Handed, Timely};

/// How often, at most, the log sums up late frames while they happen.
const LOG_EVERY: Duration = Duration::from_secs(10);

/// What became of the frames handed to DFN3 in a call, so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FrameCounts {
    /// Handed over.
    pub frames: u64,
    /// Whose result wasn't back within the wait, with the model free for it
    /// ([`Timely::Late`]).
    pub late: u64,
    /// Whose result wasn't back either, excused: right behind a missed frame, or just
    /// after a (re)start ([`Timely::Burst`]).
    pub bursts: u64,
    /// That went out as a stand-in: late or excused.
    pub stood_in: u64,
}

impl FrameCounts {
    fn since(self, before: FrameCounts) -> FrameCounts {
        FrameCounts {
            frames: self.frames.saturating_sub(before.frames),
            late: self.late.saturating_sub(before.late),
            bursts: self.bursts.saturating_sub(before.bursts),
            stood_in: self.stood_in.saturating_sub(before.stood_in),
        }
    }
}

/// [`FrameCounts`], kept by the audio thread: lock-free, a few relaxed adds a frame.
#[derive(Debug, Default)]
pub(crate) struct Counters {
    frames: AtomicU64,
    late: AtomicU64,
    bursts: AtomicU64,
    stood_in: AtomicU64,
}

impl Counters {
    /// Counts one frame handed to DFN3.
    pub(crate) fn note(&self, handed: Handed) {
        self.frames.fetch_add(1, Ordering::Relaxed);
        match handed.timely {
            Timely::OnTime => {}
            Timely::Late => {
                self.late.fetch_add(1, Ordering::Relaxed);
            }
            Timely::Burst => {
                self.bursts.fetch_add(1, Ordering::Relaxed);
            }
        }
        if handed.stood_in {
            self.stood_in.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn read(&self) -> FrameCounts {
        FrameCounts {
            frames: self.frames.load(Ordering::Relaxed),
            late: self.late.load(Ordering::Relaxed),
            bursts: self.bursts.load(Ordering::Relaxed),
            stood_in: self.stood_in.load(Ordering::Relaxed),
        }
    }
}

/// When to sum up late frames in the log: at the first stand-in, then at most once each
/// [`LOG_EVERY`] while more go out.
#[derive(Debug, Default)]
pub(crate) struct LateLog {
    /// When it last summed up, and the counts it had then.
    last: Option<(Instant, FrameCounts)>,
}

impl LateLog {
    /// What to sum up at `now`, given the counts so far: what happened since the last
    /// summary, if a stand-in went out since and it's time. Nothing otherwise.
    pub(crate) fn due(&mut self, now: Instant, counts: FrameCounts) -> Option<FrameCounts> {
        let (since, logged) = match self.last {
            Some((at, logged)) => (Some(at), logged),
            None => (None, FrameCounts::default()),
        };
        let new = counts.since(logged);
        if new.stood_in == 0 || since.is_some_and(|at| now.duration_since(at) < LOG_EVERY) {
            return None;
        }
        self.last = Some((now, counts));
        Some(new)
    }

    /// Logs a summary if one is due (see [`Self::due`]).
    pub(crate) fn log(&mut self, now: Instant, counts: FrameCounts) {
        if let Some(new) = self.due(now, counts) {
            tracing::warn!(
                frames = new.frames,
                late = new.late,
                bursts = new.bursts,
                stood_in = new.stood_in,
                "noise suppression: DFN3's results came back late; stand-ins went out"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(frames: u64, late: u64, bursts: u64, stood_in: u64) -> FrameCounts {
        FrameCounts {
            frames,
            late,
            bursts,
            stood_in,
        }
    }

    #[test]
    fn late_frames_are_summed_up_at_once_then_once_each_ten_seconds_while_they_go_on() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut log = LateLog::default();
        assert_eq!(log.due(at(0), counts(100, 0, 5, 0)), None, "all on time");
        assert_eq!(
            log.due(at(1), counts(200, 1, 5, 1)),
            Some(counts(200, 1, 5, 1)),
            "the first stand-in, at once"
        );
        assert_eq!(log.due(at(5), counts(600, 3, 9, 4)), None, "not yet");
        assert_eq!(
            log.due(at(11), counts(1_200, 3, 9, 4)),
            Some(counts(1_000, 2, 4, 3)),
            "what happened since"
        );
        assert_eq!(
            log.due(at(30), counts(3_100, 3, 20, 4)),
            None,
            "no stand-in since: nothing to say"
        );
        assert_eq!(
            log.due(at(31), counts(3_200, 3, 20, 5)),
            Some(counts(2_000, 0, 11, 1)),
            "back to late after a quiet spell, at once"
        );
    }
}
