//! Somebody watching whose line can't carry a large picture (#1064): a share is one picture for
//! everybody, so they can't be sent a smaller one alone. But they needn't ask for the large one.
//! After [`STOPS`] stops within [`WITHIN`] their app no longer does, until the share is over or
//! they close it: opened again, it's tried anew.
//!
//! Who watches is told, once, and only as the picture really got smaller: while somebody else
//! shows it large it doesn't.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{ShareFrame, ShareId};

const STOPS: usize = 3;
const WITHIN: Duration = Duration::from_secs(2 * 60);
/// A stop without a picture in between is a new one only after this long: a moment without a
/// network is one stop, however often it was asked for a picture meanwhile.
const LASTS: Duration = Duration::from_secs(10);

/// The shares watched, and how well their pictures come.
#[derive(Debug, Default)]
pub(crate) struct NarrowLines(Mutex<HashMap<ShareId, Line>>);

#[derive(Debug, Default)]
struct Line {
    /// The last picture had more lines than the smallest size.
    large: bool,
    stops: Vec<Instant>,
    /// A picture came since the last stop.
    came: bool,
    gave_up: bool,
    told: bool,
}

impl NarrowLines {
    fn lock(&self) -> MutexGuard<'_, HashMap<ShareId, Line>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A picture of `of` came. Whether to say now that it's smaller because of the line.
    pub(crate) fn came(&self, of: ShareId, frame: &ShareFrame) -> bool {
        let mut lines = self.lock();
        let line = lines.entry(of).or_default();
        (line.large, line.came) = (larger_than_usual(frame), true);
        let tell = line.gave_up && !line.large && !line.told;
        line.told |= tell;
        tell
    }

    /// The picture of `of` stopped, though you `asked` for a large one. Whether that was once
    /// too often: no more is asked for from now on.
    pub(crate) fn stopped(&self, of: ShareId, asked: bool, now: Instant) -> bool {
        let mut lines = self.lock();
        let line = lines.entry(of).or_default();
        let lasts = |last: &Instant| !line.came && now.duration_since(*last) < LASTS;
        if !asked || !line.large || line.gave_up || line.stops.last().is_some_and(lasts) {
            return false;
        }
        line.stops.retain(|at| now.duration_since(*at) < WITHIN);
        line.stops.push(now);
        line.came = false;
        line.gave_up = line.stops.len() >= STOPS;
        line.gave_up
    }

    /// Whether your line doesn't carry a large picture of `of`.
    pub(crate) fn gave_up(&self, of: ShareId) -> bool {
        self.lock().get(&of).is_some_and(|line| line.gave_up)
    }

    /// You no longer watch it, or it's over.
    pub(crate) fn forget(&self, of: ShareId) {
        self.lock().remove(&of);
    }
}

fn larger_than_usual(frame: &ShareFrame) -> bool {
    let usual = super::share::USUAL_LINES;
    let (long, short) = (frame.width.max(frame.height), frame.width.min(frame.height));
    short > usual || long > usual * 16 / 9
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use yapp_domain::UserId;

    use super::*;
    use crate::call::Picture;

    struct Watched {
        lines: NarrowLines,
        of: ShareId,
        from: Instant,
    }

    impl Watched {
        fn new() -> Self {
            Watched {
                lines: NarrowLines::default(),
                of: UserId::new().into(),
                from: Instant::now(),
            }
        }

        fn came(&self, width: u32, height: u32) -> bool {
            let picture = Picture::Native(Arc::new(()));
            let frame = ShareFrame {
                width,
                height,
                picture,
            };
            self.lines.came(self.of, &frame)
        }

        fn stops_after(&self, seconds: u64) -> bool {
            let at = self.from + Duration::from_secs(seconds);
            self.lines.stopped(self.of, true, at)
        }
    }

    #[test]
    fn after_three_stops_no_large_picture_is_asked_for_until_its_opened_again() {
        let watched = Watched::new();
        for (at, gives_up) in [(0, false), (20, false), (40, true)] {
            assert!(!watched.came(2560, 1440));
            assert_eq!(watched.stops_after(at), gives_up, "{at}");
        }
        assert!(watched.lines.gave_up(watched.of));
        assert!(!watched.came(2560, 1440), "somebody else shows it large");
        assert!(watched.came(1920, 1080), "now it's smaller");
        assert!(!watched.came(1920, 1080), "said once");
        watched.lines.forget(watched.of);
        assert!(!watched.lines.gave_up(watched.of));
    }

    #[test]
    fn a_few_seconds_without_a_network_are_one_stop() {
        let watched = Watched::new();
        watched.came(2560, 1440);
        assert!([0, 2, 4, 6, 8].iter().all(|at| !watched.stops_after(*at)));
        // But one that lasts isn't.
        assert!(!watched.stops_after(10));
        assert!(watched.stops_after(20));
    }

    #[test]
    fn stops_now_and_then_or_of_a_small_picture_dont_count() {
        let watched = Watched::new();
        for at in [0, 70, 140, 210] {
            watched.came(3840, 2160);
            assert!(!watched.stops_after(at), "{at}");
        }
        let small = Watched::new();
        for at in [0, 20, 40, 60] {
            small.came(1080, 1920);
            assert!(!small.stops_after(at), "{at}");
        }
        let shown_small = Watched::new();
        for at in [0, 20, 40] {
            shown_small.came(2560, 1440);
            let at = shown_small.from + Duration::from_secs(at);
            assert!(!shown_small.lines.stopped(shown_small.of, false, at));
        }
    }
}
