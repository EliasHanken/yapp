//! Who finds the person where the system can do it too (Apple's outline on a Mac,
//! `apple.rs`): the system, for every picture, or our model when the system's is late or
//! fails. How our model runs, and how large the picture is, stays the [`ladder`]'s to say.
//!
//! Three ways, each a step down from the one before:
//! 1. [`By::Own`]: a picture waits for its own outline, [`OWN`] at the longest. One that
//!    doesn't come in time goes with the outline before it, carried along with the person;
//!    so a picture is never more than that late, and lateness never adds up.
//! 2. [`By::Beside`]: outlines come too late for that more often than not. No picture waits
//!    any more; each has the newest outline, carried along.
//! 3. [`By::Ours`]: they come later than [`LATE`] too often, or not at all.
//!
//! It goes back up by itself, after 30 s at first and twice as long each time, up to five
//! minutes. From the second way, once outlines are well in time. From the third, once a few
//! made on the side were: ours goes on meanwhile, so a try that fails costs nobody a picture
//! without an outline.
//!
//! [`ladder`]: super::ladder

use std::time::{Duration, Instant};

use super::ladder::{COOL_DOWN, COOL_DOWN_MAX, FRESH, WINDOW};

/// The longest a picture waits for its own outline: with the time it takes to put it
/// together, it's on its way before the next one comes.
pub(crate) const OWN: Duration = Duration::from_millis(20);
/// An outline that took longer is no better than one of ours, which come every 100 ms.
const LATE: Duration = Duration::from_millis(100);
/// How long the first outline may take: Vision sets itself up then, 0.2 to 0.8 s here.
const FIRST: Duration = Duration::from_secs(2);
/// Quick outlines on the side before the system is trusted again, and how far apart. The
/// first of each round doesn't count: it sets itself up in that one.
const TRIALS: u32 = 4;
const APART: Duration = Duration::from_millis(500);
/// One of those must be quicker than this: well before the next picture but one.
const QUICK: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    Own,
    Beside,
    Ours,
}

#[derive(Debug)]
pub(crate) struct Finder {
    by: By,
    /// When the system was first asked, until its first outline comes.
    first: Option<Instant>,
    /// The window being counted: when it began, outlines in it, those past [`OWN`] and
    /// those past [`LATE`].
    window: Option<Instant>,
    made: u32,
    missed: u32,
    late: u32,
    /// When it last changed ways, and the pause before it may go back up.
    since: Option<Instant>,
    pause: Duration,
    /// Outlines on the side that were quick, one after another, and when the last was due.
    quick: u32,
    /// The first of this round came.
    warm: bool,
    tried: Option<Instant>,
}

impl Finder {
    /// With the system's outline to be had or not.
    pub(crate) fn new(system: bool) -> Self {
        Finder {
            by: if system { By::Own } else { By::Ours },
            first: None,
            window: None,
            made: 0,
            missed: 0,
            late: 0,
            since: None,
            pause: COOL_DOWN,
            quick: 0,
            warm: false,
            tried: None,
        }
    }

    pub(crate) fn by(&self) -> By {
        self.by
    }

    /// Whether a picture waits for its own outline: not while the system sets itself up.
    pub(crate) fn waits(&self) -> bool {
        self.by == By::Own && self.first.is_none()
    }

    /// Whether outlines are being made on the side.
    pub(crate) fn trying(&self) -> bool {
        self.tried.is_some()
    }

    /// The system made an outline in `took`.
    pub(crate) fn made(&mut self, now: Instant, took: Duration) {
        if self.first.take().is_some() {
            // It set itself up in that one: it says nothing of the next.
            return;
        }
        let start = *self.window.get_or_insert(now);
        self.made += 1;
        self.missed += u32::from(took > OWN);
        self.late += u32::from(took > LATE);
        if now.saturating_duration_since(start) < WINDOW {
            return;
        }
        let (made, missed, late) = (self.made, self.missed, self.late);
        self.count_anew();
        let paused = self
            .since
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        match self.by {
            _ if late * 10 > made => self.to(now, By::Ours),
            By::Own if missed * 2 > made => self.to(now, By::Beside),
            // Fewer than half as many as would send it down again.
            By::Beside if missed * 4 < made && paused >= self.pause => self.back_to(now, By::Own),
            // It held: the next time isn't held against it.
            By::Own if paused >= COOL_DOWN_MAX => self.pause = COOL_DOWN,
            _ => {}
        }
    }

    /// The system was asked and hasn't answered for so `long`.
    pub(crate) fn unanswered(&mut self, now: Instant, long: Duration) {
        let most = match self.first {
            Some(_) => FIRST,
            None => FRESH,
        };
        if long > most {
            self.to(now, By::Ours);
        }
    }

    /// The system was asked for its first outline, for this effect.
    pub(crate) fn began(&mut self, now: Instant) {
        self.first = Some(now);
    }

    /// The system's failed, or panicked.
    pub(crate) fn failed(&mut self, now: Instant) {
        self.to(now, By::Ours);
    }

    /// Whether an outline of the system's is to be made on the side now.
    pub(crate) fn trial_due(&mut self, now: Instant) -> bool {
        let paused = |at| now.saturating_duration_since(at) >= self.pause;
        if self.by != By::Ours || !self.since.is_some_and(paused) {
            return false;
        }
        let due = self
            .tried
            .is_none_or(|at| now.saturating_duration_since(at) >= APART);
        if due {
            self.tried = Some(now);
        }
        due
    }

    /// Whether one being made on the side for so `long` won't do any more.
    pub(crate) fn try_failed(&self, long: Duration) -> bool {
        long > if self.warm { FRESH } else { FIRST }
    }

    /// One made on the side took so long, or none came (`None`). Whether the system is back.
    pub(crate) fn tried(&mut self, now: Instant, took: Option<Duration>) -> bool {
        let warm = std::mem::replace(&mut self.warm, true);
        if !warm && took.is_some() {
            // However slow: else a computer slow to set it up would never get it back.
            return false;
        }
        if took.is_none_or(|took| took > QUICK) {
            self.to(now, By::Ours);
            self.pause_longer();
            return false;
        }
        self.quick += 1;
        let back = self.quick >= TRIALS;
        if back {
            self.back_to(now, By::Own);
        }
        back
    }

    fn back_to(&mut self, now: Instant, by: By) {
        self.to(now, by);
        self.pause_longer();
    }

    fn to(&mut self, now: Instant, by: By) {
        if self.by != by {
            tracing::debug!(from = ?self.by, to = ?by, "camera effect: who finds you");
        }
        self.by = by;
        self.since = Some(now);
        (self.first, self.tried, self.quick, self.warm) = (None, None, 0, false);
        self.count_anew();
    }

    fn count_anew(&mut self) {
        self.window = None;
        (self.made, self.missed, self.late) = (0, 0, 0);
    }

    /// The next pause is twice as long.
    fn pause_longer(&mut self) {
        self.pause = (self.pause * 2).min(COOL_DOWN_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(33_333);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Outlines that took `took`, one for each picture, for `long`.
    fn outlines(finder: &mut Finder, at: &mut Instant, long: Duration, took: Duration) {
        let end = *at + long;
        while *at < end {
            finder.made(*at, took);
            *at += FRAME;
        }
    }

    /// Every outline past [`OWN`], until none is waited for: within two windows.
    fn too_late_to_wait_for(finder: &mut Finder, at: &mut Instant) {
        let until = *at + 2 * WINDOW + FRAME;
        while finder.by() == By::Own {
            assert!(*at < until);
            outlines(finder, at, FRAME, OWN + ms(5));
        }
        assert_eq!(finder.by(), By::Beside);
    }

    /// The trials it asks for within `long`, each taking `took`: when it's back, if it is.
    fn trials(
        finder: &mut Finder,
        at: &mut Instant,
        long: Duration,
        took: Option<Duration>,
    ) -> Option<Instant> {
        let end = *at + long;
        while *at < end {
            if finder.trial_due(*at) && finder.tried(*at, took) {
                return Some(*at);
            }
            *at += FRAME;
        }
        None
    }

    #[test]
    fn without_the_systems_it_is_always_ours() {
        let (mut finder, now) = (Finder::new(false), Instant::now());
        assert_eq!(finder.by(), By::Ours);
        assert!(!finder.trial_due(now + COOL_DOWN_MAX));
    }

    #[test]
    fn a_slow_start_is_no_reason_to_step_down() {
        let (mut finder, at) = (Finder::new(true), Instant::now());
        finder.began(at);
        finder.unanswered(at + ms(800), ms(800));
        assert_eq!(finder.by(), By::Own);
        finder.made(at + ms(800), ms(800));
        assert_eq!((finder.by(), finder.late), (By::Own, 0));
        // But not for ever.
        let mut finder = Finder::new(true);
        finder.began(at);
        finder.unanswered(at + FIRST + FRAME, FIRST + FRAME);
        assert_eq!(finder.by(), By::Ours);
    }

    /// Between the two limits nothing changes, whichever way it runs: no flapping.
    #[test]
    fn a_few_that_miss_their_picture_change_nothing() {
        let (mut finder, mut at) = (Finder::new(true), Instant::now());
        for n in 0..9000 {
            let took = if n % 5 < 2 { OWN + ms(5) } else { ms(14) };
            finder.made(at, took);
            at += FRAME;
            assert_eq!(finder.by(), By::Own);
        }
        too_late_to_wait_for(&mut finder, &mut at);
        for n in 0..9000 {
            let took = if n % 5 < 2 { OWN + ms(5) } else { ms(14) };
            finder.made(at, took);
            at += FRAME;
            assert_eq!(finder.by(), By::Beside);
        }
    }

    #[test]
    fn when_most_miss_their_picture_none_waits_until_they_are_quick_again() {
        let (mut finder, mut at) = (Finder::new(true), Instant::now());
        for pause in [30, 60, 120, 240, 300, 300].map(Duration::from_secs) {
            too_late_to_wait_for(&mut finder, &mut at);
            let left = pause - 2 * FRAME;
            outlines(&mut finder, &mut at, left, ms(14));
            assert_eq!(finder.by(), By::Beside, "not before {pause:?}");
            outlines(&mut finder, &mut at, WINDOW + 4 * FRAME, ms(14));
            assert_eq!(finder.by(), By::Own, "after {pause:?}");
        }
        // It held for long: the next pause is a short one again.
        outlines(&mut finder, &mut at, COOL_DOWN_MAX + 2 * WINDOW, ms(14));
        assert_eq!(finder.pause, COOL_DOWN);
    }

    #[test]
    fn late_stuck_or_failed_it_is_ours() {
        let start = Instant::now();
        let step_down: [fn(&mut Finder, &mut Instant); 3] = [
            |finder, at| outlines(finder, at, WINDOW + 4 * LATE, LATE + ms(1)),
            |finder, at| finder.unanswered(*at, FRESH + ms(1)),
            |finder, at| finder.failed(*at),
        ];
        for down in step_down {
            let (mut finder, mut at) = (Finder::new(true), start);
            down(&mut finder, &mut at);
            assert_eq!(finder.by(), By::Ours);
            finder.unanswered(at, FRESH);
        }
        let mut finder = Finder::new(true);
        finder.unanswered(start, FRESH);
        assert_eq!(finder.by(), By::Own, "just in time");
    }

    /// A game ends, say: the system's comes back by itself, however long it lasted.
    #[test]
    fn it_comes_back_after_a_few_quick_ones_on_the_side() {
        let (mut finder, mut at) = (Finder::new(true), Instant::now());
        finder.failed(at);
        let quick = Some(ms(20));
        assert!(trials(&mut finder, &mut at, COOL_DOWN - FRAME, quick).is_none());
        // Two hours of a game: tried all along, never for nothing in front of anybody.
        for slow in [Some(QUICK + ms(1)), None] {
            assert!(trials(&mut finder, &mut at, ms(3_600_000), slow).is_none());
            assert_eq!(finder.by(), By::Ours);
        }
        let ended = at;
        let back = trials(&mut finder, &mut at, 2 * COOL_DOWN_MAX, quick).expect("back");
        assert!(back - ended <= COOL_DOWN_MAX + (TRIALS + 1) * (APART + FRAME));
        assert_eq!(finder.by(), By::Own);
    }

    /// An older Mac: setting itself up takes most of a second, each time it's tried anew.
    #[test]
    fn a_slow_start_on_the_side_is_no_reason_to_stay_with_ours() {
        let (mut finder, mut at) = (Finder::new(true), Instant::now());
        finder.failed(at);
        at += COOL_DOWN;
        assert!(finder.trial_due(at));
        assert!(!finder.try_failed(ms(900)), "it may take its time");
        assert!(finder.try_failed(FIRST + ms(1)), "but not for ever");
        assert!(!finder.tried(at, Some(ms(900))));
        assert!(finder.try_failed(FRESH + ms(1)), "the next may not");
        for n in 1..=TRIALS {
            at += APART;
            assert!(finder.trial_due(at));
            assert_eq!(finder.tried(at, Some(ms(45))), n == TRIALS, "quick one {n}");
        }
        assert_eq!(finder.by(), By::Own);
        // Each round starts with one that doesn't count.
        finder.failed(at);
        at += 2 * COOL_DOWN;
        assert!(finder.trial_due(at) && !finder.try_failed(ms(900)));
    }

    #[test]
    fn one_slow_trial_among_quick_ones_is_enough_to_wait_longer() {
        let (mut finder, mut at) = (Finder::new(true), Instant::now());
        finder.failed(at);
        at += COOL_DOWN;
        for took in [20, 20, 20, 20, 60] {
            assert!(finder.trial_due(at));
            assert!(!finder.tried(at, Some(ms(took))));
            at += APART;
        }
        assert!(!finder.trial_due(at + COOL_DOWN));
        assert!(finder.trial_due(at + 2 * COOL_DOWN));
    }
}
