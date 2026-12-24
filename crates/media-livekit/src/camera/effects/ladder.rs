//! When the effect is too slow for this machine (camera plan, "Too slow"), modelled on
//! noise suppression's budget and cool-down (`noise/budget.rs`, `noise/processor.rs`).
//!
//! A frame is late when the newest mask is older than [`FRESH`]: it goes out fully
//! blurred. Frames are counted in windows of [`WINDOW`]; a window with more than one
//! late frame in [`LATE_SHARE`] steps down: masks less often, then a smaller picture.
//! A frame is slow when working on it took longer than [`BUDGET`]; a window with as many
//! slow frames goes straight to the smaller picture, as fewer masks don't make a frame
//! cheaper. Slow at that size too changes nothing more: the picture is as good as it gets.
//! Past the last step the effect gives up: every frame fully blurred, the app told why,
//! and another try after a cool-down of 30 s, doubling each time up to five minutes. A
//! segmenter that fails or panics gives up at once, the same way. None of this ever
//! turns the effect off: only the person does.

use std::time::{Duration, Instant};

use yapp_client_core::call::CameraEffectFallback;

/// A mask older than this is not used: the frame goes out fully blurred.
pub(crate) const FRESH: Duration = Duration::from_millis(250);
/// Frames are judged in windows this long.
pub(crate) const WINDOW: Duration = Duration::from_secs(3);
/// A window with more late frames than one in this many steps down.
const LATE_SHARE: u32 = 10;
/// The longest a frame may take on the camera's thread, by the plan's target for Windows.
pub(crate) const BUDGET: Duration = Duration::from_millis(8);
/// The first cool-down after giving up, and the longest.
pub(crate) const COOL_DOWN: Duration = Duration::from_secs(30);
pub(crate) const COOL_DOWN_MAX: Duration = Duration::from_secs(300);

/// How the effect runs at one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Step {
    /// Time between masks.
    pub(crate) every: Duration,
    /// The largest picture worked on and sent.
    pub(crate) max: (u32, u32),
}

/// 10 masks a second at 720p (the spike measured 17.8 ms a mask on the reference Mac),
/// then 7.5, then 7.5 at 640×360.
pub(crate) const STEPS: [Step; 3] = [
    Step {
        every: Duration::from_millis(100),
        max: (1280, 720),
    },
    Step {
        every: Duration::from_micros(133_333),
        max: (1280, 720),
    },
    Step {
        every: Duration::from_micros(133_333),
        max: (640, 360),
    },
];

#[derive(Debug)]
pub(crate) struct Ladder {
    step: usize,
    /// Why it gave up, while it has.
    gave_up: Option<CameraEffectFallback>,
    retry_at: Option<Instant>,
    cool_down: Duration,
    /// The window being counted: when it began, frames in it, late ones, slow ones.
    window: Option<Instant>,
    seen: u32,
    late: u32,
    slow: u32,
}

impl Default for Ladder {
    fn default() -> Self {
        Ladder {
            step: 0,
            gave_up: None,
            retry_at: None,
            cool_down: COOL_DOWN,
            window: None,
            seen: 0,
            late: 0,
            slow: 0,
        }
    }
}

impl Ladder {
    /// How the effect runs now; `None` while it has given up (every frame fully blurred,
    /// no masks made).
    pub(crate) fn step(&self) -> Option<Step> {
        match self.gave_up {
            Some(_) => None,
            None => Some(STEPS[self.step]),
        }
    }

    /// What the app is told: `None` while the effect runs as chosen.
    pub(crate) fn fallback(&self) -> Option<CameraEffectFallback> {
        self.gave_up
            .or((self.step > 0).then_some(CameraEffectFallback::Reduced))
    }

    /// One frame sent at `now`, `late` if it had no fresh mask.
    pub(crate) fn note(&mut self, now: Instant, late: bool) {
        if self.gave_up.is_some() {
            return;
        }
        let start = *self.window.get_or_insert(now);
        if now.duration_since(start) >= WINDOW {
            let too_many = |frames: u32| frames * LATE_SHARE > self.seen;
            let (late, slow) = (too_many(self.late), too_many(self.slow));
            self.window = Some(now);
            (self.seen, self.late, self.slow) = (0, 0, 0);
            self.step += usize::from(late);
            if let (true, Some(smaller)) = (slow, self.smaller_picture()) {
                self.step = smaller;
            }
            if self.step == STEPS.len() {
                self.give_up(now, CameraEffectFallback::TooSlow);
                return;
            }
        }
        self.seen += 1;
        self.late += u32::from(late);
    }

    /// Working on the frame last noted took `time`.
    pub(crate) fn spent(&mut self, time: Duration) {
        self.slow += u32::from(time > BUDGET);
    }

    /// The first step from here with a smaller picture.
    fn smaller_picture(&self) -> Option<usize> {
        let now = STEPS.get(self.step)?.max;
        STEPS.iter().position(|step| step.max.0 < now.0)
    }

    /// The segmenter failed or panicked at `now`.
    pub(crate) fn failed(&mut self, now: Instant) {
        if self.gave_up.is_none() {
            self.give_up(now, CameraEffectFallback::Unavailable);
        }
    }

    /// Whether the cool-down ended at `now`: if so it starts again from the first step.
    pub(crate) fn retry_due(&mut self, now: Instant) -> bool {
        if self.retry_at.is_none_or(|at| now < at) {
            return false;
        }
        let cool_down = self.cool_down;
        *self = Ladder {
            cool_down,
            ..Ladder::default()
        };
        true
    }

    fn give_up(&mut self, now: Instant, why: CameraEffectFallback) {
        tracing::warn!(
            ?why,
            "camera effect: every frame fully blurred until it's tried again"
        );
        self.gave_up = Some(why);
        self.retry_at = Some(now + self.cool_down);
        self.cool_down = (self.cool_down * 2).min(COOL_DOWN_MAX);
        self.window = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(33_333);

    /// Frames at 30 a second for `long`, every `late_every`th late (0: none).
    fn frames(ladder: &mut Ladder, at: &mut Instant, long: Duration, late_every: u32) {
        let end = *at + long;
        let mut n = 0;
        while *at < end {
            n += 1;
            ladder.note(*at, late_every > 0 && n % late_every == 0);
            *at += FRAME;
        }
    }

    #[test]
    fn a_late_frame_now_and_then_changes_nothing() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        frames(&mut ladder, &mut at, Duration::from_secs(60), 12);
        assert_eq!(ladder.step(), Some(STEPS[0]));
        assert_eq!(ladder.fallback(), None);
    }

    #[test]
    fn late_for_a_window_steps_down_then_gives_up_then_tries_again_later_each_time() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        // Every frame late.
        frames(&mut ladder, &mut at, WINDOW + 2 * FRAME, 1);
        assert_eq!(ladder.step(), Some(STEPS[1]), "fewer masks");
        assert_eq!(ladder.fallback(), Some(CameraEffectFallback::Reduced));
        frames(&mut ladder, &mut at, WINDOW + 2 * FRAME, 1);
        assert_eq!(ladder.step(), Some(STEPS[2]), "a smaller picture");
        while ladder.step().is_some() {
            ladder.note(at, true);
            at += FRAME;
        }
        assert_eq!(
            ladder.fallback(),
            Some(CameraEffectFallback::TooSlow),
            "gave up"
        );

        let gave_up = at - FRAME;
        assert!(!ladder.retry_due(gave_up + COOL_DOWN - FRAME));
        assert!(ladder.retry_due(gave_up + COOL_DOWN), "after 30 s");
        assert_eq!(ladder.step(), Some(STEPS[0]), "from the start");
        assert_eq!(ladder.fallback(), None);

        // Too slow again: twice as long this time, and never past five minutes.
        at = gave_up + COOL_DOWN;
        frames(&mut ladder, &mut at, 3 * WINDOW + 6 * FRAME, 1);
        assert_eq!(ladder.step(), None);
        assert!(!ladder.retry_due(at + COOL_DOWN));
        assert!(ladder.retry_due(at + 2 * COOL_DOWN));
        for _ in 0..6 {
            ladder.failed(at);
            assert!(ladder.retry_due(at + COOL_DOWN_MAX));
        }
    }

    /// Frames at 30 a second for `long`, every `slow_every`th over the budget (0: none).
    fn slow_frames(ladder: &mut Ladder, at: &mut Instant, long: Duration, slow_every: u32) {
        let end = *at + long;
        let mut n = 0;
        while *at < end {
            n += 1;
            ladder.note(*at, false);
            let slow = slow_every > 0 && n % slow_every == 0;
            ladder.spent(if slow { BUDGET * 3 / 2 } else { BUDGET / 2 });
            *at += FRAME;
        }
    }

    #[test]
    fn a_slow_frame_now_and_then_changes_nothing() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        slow_frames(&mut ladder, &mut at, Duration::from_secs(60), 12);
        assert_eq!(ladder.step(), Some(STEPS[0]));
    }

    #[test]
    fn frames_too_slow_for_a_window_make_the_picture_smaller_for_good() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        slow_frames(&mut ladder, &mut at, WINDOW - FRAME, 1);
        assert_eq!(ladder.step(), Some(STEPS[0]), "not before a whole window");
        slow_frames(&mut ladder, &mut at, 3 * FRAME, 1);
        // Fewer masks wouldn't make a frame any cheaper: straight to fewer pixels.
        assert_eq!(ladder.step(), Some(STEPS[2]));
        assert_eq!(ladder.fallback(), Some(CameraEffectFallback::Reduced));
        // Fast enough now, or still not: it stays, neither back up nor given up.
        for slow_every in [0, 1] {
            slow_frames(&mut ladder, &mut at, 3 * WINDOW, slow_every);
            assert_eq!(ladder.step(), Some(STEPS[2]));
        }
    }

    #[test]
    fn a_failed_segmenter_gives_up_at_once() {
        let mut ladder = Ladder::default();
        let now = Instant::now();
        ladder.failed(now);
        assert_eq!(ladder.step(), None);
        assert_eq!(ladder.fallback(), Some(CameraEffectFallback::Unavailable));
        assert!(ladder.retry_due(now + COOL_DOWN));
    }
}
