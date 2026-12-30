//! When the effect is too slow for this machine (camera plan, "Too slow"), modelled on
//! noise suppression's budget and cool-down (`noise/budget.rs`, `noise/processor.rs`).
//!
//! A frame is late when the newest mask is older than [`FRESH`]: it goes out fully
//! blurred. Frames are counted in windows of [`WINDOW`]; a window with more than one
//! late frame in [`LATE_SHARE`] steps down: masks less often, then a smaller picture.
//! A frame is slow when working on it took longer than [`BUDGET`]; a window with as many
//! slow frames goes straight to the smaller picture, as fewer masks don't make a frame
//! cheaper. Either may have been a game starting, so it goes back to where it was after a
//! pause, once masks are in time and frames at the smaller size are quick enough to say the
//! full one would do.
//! Past the last step the effect gives up: every frame fully blurred, the app told why,
//! and another try after a cool-down. A segmenter that fails or panics gives up at once,
//! the same way. Both pauses are 30 s at first, doubling each time up to five minutes.
//! Where going back brought late masks three times in a row, it stays at the lower step.
//! None of this ever turns the effect off: only the person does.

use std::time::{Duration, Instant};

use yapp_client_core::call::CameraEffectFallback;

/// A mask older than this is not used: the frame goes out fully blurred.
pub(crate) const FRESH: Duration = Duration::from_millis(250);
/// Frames are judged in windows this long.
pub(crate) const WINDOW: Duration = Duration::from_secs(3);
/// A window with more late frames than one in this many steps down.
const LATE_SHARE: u32 = 10;
/// The longest a frame may take on the camera's thread: half the time there is until the
/// next one. The plan's target of 8 ms is for the median on a computer of today; an older
/// one is better off with a busier core than with a quarter of the pixels.
pub(crate) const BUDGET: Duration = Duration::from_millis(16);
/// How many times as long a frame takes at full size as at the smaller one: 2.6 to 3.4
/// measured (`edge_check/cost.rs`), less than it has pixels. Up to 6.5 for the first look on
/// Linux (`docs/research/camera-edges.md`): then the full size is tried, and left again if
/// it's too slow after all.
const FULL_TAKES: u32 = 3;
/// The first pause before a smaller picture is full size again, or the effect is tried
/// again after giving up; and the longest.
pub(crate) const COOL_DOWN: Duration = Duration::from_secs(30);
pub(crate) const COOL_DOWN_MAX: Duration = Duration::from_secs(300);

/// How often it goes back and has late masks again before it stays where they're in time.
/// Each time costs up to a window of fully blurred frames, and nothing at the lower step
/// says beforehand whether it will do.
const TRIES: u32 = 3;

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
    /// The step it was at before it was too slow, and when it may go back there.
    back: Option<(usize, Instant)>,
    /// When it last went back, and how often in a row masks were late again soon after.
    went_back: Option<Instant>,
    in_vain: u32,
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
            back: None,
            went_back: None,
            in_vain: 0,
            window: None,
            seen: 0,
            late: 0,
            slow: 0,
        }
    }
}

impl Ladder {
    /// One at `step` already.
    #[cfg(test)]
    pub(crate) fn at(step: usize) -> Ladder {
        Ladder {
            step,
            ..Ladder::default()
        }
    }

    /// Slow frames in the window being counted.
    #[cfg(test)]
    pub(crate) fn slow(&self) -> u32 {
        self.slow
    }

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
            match (slow, self.smaller_picture(), self.back) {
                (true, Some(smaller), _) => self.step_down(now, smaller),
                _ if late => self.masks_late(now),
                (false, _, Some((before, due))) if now >= due => {
                    self.back = None;
                    self.went_back = Some(now);
                    self.step = before;
                    self.pause_longer();
                }
                _ => {}
            }
            if self.step == STEPS.len() {
                self.give_up(now, CameraEffectFallback::TooSlow);
                return;
            }
        }
        self.seen += 1;
        self.late += u32::from(late);
    }

    /// A step down for late masks; for good, if going back was in vain too often.
    fn masks_late(&mut self, now: Instant) {
        if self.back.is_none() {
            let soon = |at| now.duration_since(at) < COOL_DOWN_MAX;
            self.in_vain = match self.went_back {
                Some(at) if soon(at) => self.in_vain + 1,
                _ => 0,
            };
        }
        self.step_down(now, self.step + 1);
        if self.in_vain >= TRIES {
            self.back = None;
        }
    }

    /// To `step`, and back to where it was at first after a pause.
    fn step_down(&mut self, now: Instant, step: usize) {
        let before = self.back.map_or(self.step, |(before, _)| before);
        self.back = Some((before, now + self.cool_down));
        self.step = step;
    }

    /// Working on the frame last noted took `time`. At the smaller size it's slow if one
    /// at full size would have been.
    pub(crate) fn spent(&mut self, time: Duration) {
        let at_full_size = match self.smaller_picture() {
            Some(_) => time,
            None => time * FULL_TAKES,
        };
        self.slow += u32::from(at_full_size > BUDGET);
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
        self.pause_longer();
        self.window = None;
    }

    /// The next pause is twice as long.
    fn pause_longer(&mut self) {
        self.cool_down = (self.cool_down * 2).min(COOL_DOWN_MAX);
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

    /// Frames at 30 a second for `long`, every `slow_every`th over the budget (0: none), at
    /// the smaller size as much quicker as they are there.
    fn slow_frames(ladder: &mut Ladder, at: &mut Instant, long: Duration, slow_every: u32) {
        let end = *at + long;
        let mut n = 0;
        while *at < end {
            n += 1;
            ladder.note(*at, false);
            let slow = slow_every > 0 && n % slow_every == 0;
            let full = if slow { BUDGET * 3 / 2 } else { BUDGET / 2 };
            let small = ladder.step() == Some(STEPS[2]);
            ladder.spent(if small { full / FULL_TAKES } else { full });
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
    fn frames_too_slow_for_a_window_make_the_picture_smaller() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        slow_frames(&mut ladder, &mut at, WINDOW - FRAME, 1);
        assert_eq!(ladder.step(), Some(STEPS[0]), "not before a whole window");
        slow_frames(&mut ladder, &mut at, 3 * FRAME, 1);
        // Fewer masks wouldn't make a frame any cheaper: straight to fewer pixels.
        assert_eq!(ladder.step(), Some(STEPS[2]));
        assert_eq!(ladder.fallback(), Some(CameraEffectFallback::Reduced));
        // Never quick enough for the full size: it stays, neither tried nor given up.
        slow_frames(&mut ladder, &mut at, 2 * COOL_DOWN_MAX, 1);
        assert_eq!(ladder.step(), Some(STEPS[2]));
    }

    /// A game starting, say: the sharp picture is back soon after.
    #[test]
    fn after_a_slow_stretch_the_full_picture_comes_back_later_each_time() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        for pause in [30, 60, 120, 240, 300, 300].map(Duration::from_secs) {
            while ladder.step() == Some(STEPS[0]) {
                slow_frames(&mut ladder, &mut at, FRAME, 1);
            }
            assert_eq!(ladder.step(), Some(STEPS[2]));
            slow_frames(&mut ladder, &mut at, pause - 2 * FRAME, 0);
            assert_eq!(ladder.step(), Some(STEPS[2]), "not before {pause:?}");
            slow_frames(&mut ladder, &mut at, WINDOW + 4 * FRAME, 0);
            assert_eq!(ladder.step(), Some(STEPS[0]), "after {pause:?}");
            assert_eq!(ladder.fallback(), None);
        }
    }

    /// Late masks may have been a game starting too: they mustn't cost the sharp picture for
    /// the rest of the call.
    #[test]
    fn after_late_masks_it_goes_back_to_where_it_began() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        frames(&mut ladder, &mut at, WINDOW + 2 * FRAME, 1);
        assert_eq!(ladder.step(), Some(STEPS[1]));
        slow_frames(&mut ladder, &mut at, 2 * WINDOW, 1);
        assert_eq!(ladder.step(), Some(STEPS[2]), "slow frames too");
        slow_frames(&mut ladder, &mut at, COOL_DOWN - 2 * WINDOW, 0);
        assert_eq!(
            ladder.step(),
            Some(STEPS[2]),
            "not before the pause is over"
        );
        slow_frames(&mut ladder, &mut at, 3 * WINDOW, 0);
        assert_eq!(ladder.step(), Some(STEPS[0]));
        assert_eq!(ladder.fallback(), None);
    }

    /// A computer whose masks are in time only for fewer or smaller pictures: each try costs
    /// blurred frames, so there's an end to them.
    #[test]
    fn it_stops_going_back_when_masks_are_late_each_time() {
        let (mut ladder, mut at) = (Ladder::default(), Instant::now());
        let (mut tries, mut before) = (0, ladder.step());
        for _ in 0..2 * 3600 * 30 {
            ladder.note(at, ladder.step() == Some(STEPS[0]));
            at += FRAME;
            tries += u32::from(ladder.step() != before && ladder.step() == Some(STEPS[0]));
            before = ladder.step();
        }
        assert_eq!(tries, TRIES);
        assert_eq!(ladder.step(), Some(STEPS[1]), "and stays, not given up");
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
