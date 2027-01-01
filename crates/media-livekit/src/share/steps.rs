//! Which size a share is sent in now (#1064): one picture for everybody.
//!
//! - **The largest that somebody watching can use**, up to the one asked for. Up at once when
//!   somebody opens it large, and down only once that's been over for [`GOES_DOWN_AFTER`], so it
//!   doesn't jump back and forth.
//! - **A step down when pictures get lost** before they're sent: this computer or its line can't
//!   keep up. It's tried again after [`TRY_AGAIN_AFTER`], and each time it fails that doubles.
//! - **4K only once the chip proved it can**: it took no longer than [`QUICK`] for each picture of
//!   the size below, and lost none. 4K has a little over twice the dots and half the pictures.
//!
//! What gets lost on the way to one of those who watch counts for nothing here: that's their
//! line, and the others keep their picture.

use std::time::{Duration, Instant};

use super::encoding::ShareSize;

/// How long a size goes on after the last one who could use it.
const GOES_DOWN_AFTER: Duration = Duration::from_secs(5);
/// How long a size that lost pictures isn't tried again, the first time and at most.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(60);
const TRY_AGAIN_AT_MOST: Duration = Duration::from_secs(16 * 60);
/// More than this share of the pictures gone, in two looks in a row, is losing them.
const LOST: f64 = 0.05;
/// What a picture of 1440p may take to encode where 4K is tried. Our Mac mini takes 7 to 16 ms
/// for one, and up to 33 for one of 4K, of which it has 30 a second and several at once.
const QUICK: Duration = Duration::from_millis(22);
/// Fewer pictures than this prove nothing.
const ENOUGH: f64 = 20.0;

/// What was sent since the last look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Went {
    /// The pictures there were to send, and those that were.
    pub due: f64,
    pub sent: f64,
    /// What one took to encode.
    pub each: Duration,
}

#[derive(Debug)]
pub(super) struct Steps {
    /// The size asked for, as far as the server allows it.
    most: ShareSize,
    now: ShareSize,
    /// Since when nobody can use the size it's sent in.
    unused_since: Option<Instant>,
    /// The last look found pictures lost.
    lost: bool,
    /// No larger than this until then.
    held: Option<(ShareSize, Instant)>,
    /// How long it's held the next time.
    wait: Duration,
    chip_can: bool,
}

impl Steps {
    pub(super) fn new(most: ShareSize) -> Self {
        Steps {
            most,
            now: ShareSize::Smooth,
            unused_since: None,
            lost: false,
            held: None,
            wait: TRY_AGAIN_AFTER,
            chip_can: false,
        }
    }

    /// The size to send from `at` on, where `used` is the largest anybody watching can use and
    /// that `went` since the last look at it, in the size it's sent in. `None`: nothing was sent,
    /// or nobody looked.
    pub(super) fn next(&mut self, at: Instant, used: ShareSize, went: Option<Went>) -> ShareSize {
        if let Some(went) = went {
            self.judge(at, went);
        }
        if self.held.is_some_and(|(_, until)| at >= until) {
            self.held = None;
        }
        let mut to = used.min(self.most);
        if let Some((size, _)) = self.held {
            to = to.min(size);
        }
        if !self.chip_can {
            to = to.min(ShareSize::Sharp);
        }
        if to >= self.now || at - *self.unused_since.get_or_insert(at) >= GOES_DOWN_AFTER {
            self.goes_to(to);
        }
        self.now
    }

    /// Since the last look nothing was sent, or not all the while: nobody watched, or their line
    /// broke. What got lost before and after isn't two looks in a row.
    pub(super) fn paused(&mut self) {
        self.lost = false;
    }

    fn goes_to(&mut self, to: ShareSize) {
        self.lost &= self.now == to;
        self.now = to;
        self.unused_since = None;
    }

    fn judge(&mut self, at: Instant, went: Went) {
        let lost = went.sent < went.due * (1.0 - LOST);
        let again = std::mem::replace(&mut self.lost, lost) && lost;
        if self.now == ShareSize::Sharp && !lost && went.sent >= ENOUGH && went.each <= QUICK {
            self.chip_can = true;
        }
        if let Some(below) = self.now.below().filter(|_| again) {
            tracing::info!(from = ?self.now, to = ?below, "pictures got lost: sharing smaller");
            self.held = Some((below, at + self.wait));
            self.wait = (self.wait * 2).min(TRY_AGAIN_AT_MOST);
            self.goes_to(below);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ShareSize::{FourK, Sharp, Smooth};
    use super::*;

    const LOOK: Duration = Duration::from_secs(2);

    /// A share and the time, which goes on by [`LOOK`] with each look.
    struct Share {
        steps: Steps,
        at: Instant,
    }

    fn whole() -> Went {
        Went {
            due: 60.0,
            sent: 60.0,
            each: Duration::from_millis(8),
        }
    }

    fn losing() -> Went {
        Went {
            sent: 50.0,
            ..whole()
        }
    }

    impl Share {
        fn of(most: ShareSize) -> Share {
            Share {
                steps: Steps::new(most),
                at: Instant::now(),
            }
        }

        fn look(&mut self, used: ShareSize, went: Went) -> ShareSize {
            self.at += LOOK;
            self.steps.next(self.at, used, Some(went))
        }

        /// The sizes at each of `looks`.
        fn looks<const N: usize>(
            &mut self,
            used: ShareSize,
            went: Went,
            _: [(); N],
        ) -> [ShareSize; N] {
            [(); N].map(|()| self.look(used, went))
        }
    }

    #[test]
    fn up_at_once_and_down_only_after_some_seconds() {
        let mut share = Share::of(Sharp);
        assert_eq!(share.look(Smooth, whole()), Smooth);
        assert_eq!(share.look(Sharp, whole()), Sharp);
        assert_eq!(
            share.looks(Smooth, whole(), [(); 4]),
            [Sharp, Sharp, Sharp, Smooth]
        );
        assert_eq!(share.look(Sharp, whole()), Sharp);
        share.look(Smooth, whole());
        share.look(Smooth, whole());
        assert_eq!(share.look(Sharp, whole()), Sharp, "opened large again");
        assert_eq!(share.look(Smooth, whole()), Sharp, "counted anew");
    }

    #[test]
    fn never_more_than_was_asked_for() {
        assert_eq!(
            Share::of(Smooth).looks(FourK, whole(), [(); 2]),
            [Smooth; 2]
        );
        let mut share = Share::of(Sharp);
        assert_eq!(share.looks(FourK, whole(), [(); 3]), [Sharp; 3]);
    }

    #[test]
    fn four_k_comes_once_the_chip_was_quick_with_the_size_below() {
        let mut share = Share::of(FourK);
        assert_eq!(share.looks(FourK, whole(), [(); 3]), [Sharp, FourK, FourK]);
        let slow = Went {
            each: Duration::from_millis(30),
            ..whole()
        };
        let few = Went {
            due: 4.0,
            sent: 4.0,
            ..whole()
        };
        for went in [slow, few, losing()] {
            let sizes = Share::of(FourK).looks(FourK, went, [(); 4]);
            assert!(!sizes.contains(&FourK), "{went:?}");
        }
    }

    #[test]
    fn a_size_that_loses_pictures_goes_down_a_step_and_is_tried_again_later() {
        let mut share = Share::of(FourK);
        share.looks(FourK, whole(), [(); 3]);
        assert_eq!(share.look(FourK, losing()), FourK, "one hiccup");
        assert_eq!(share.look(FourK, whole()), FourK);
        assert_eq!(
            share.looks(FourK, losing(), [(); 2]),
            [FourK, Sharp],
            "at once, though somebody uses it"
        );
        let held = |share: &mut Share| {
            let from = share.at;
            while share.look(FourK, whole()) != FourK {}
            share.at - from
        };
        assert_eq!(held(&mut share), TRY_AGAIN_AFTER);
        share.looks(FourK, losing(), [(); 2]);
        assert_eq!(held(&mut share), TRY_AGAIN_AFTER * 2);
    }

    #[test]
    fn losing_some_before_and_after_a_pause_is_twice_one_hiccup() {
        let mut share = Share::of(Sharp);
        assert_eq!(share.looks(Sharp, whole(), [(); 2]), [Sharp; 2]);
        for _ in 0..3 {
            assert_eq!(share.look(Sharp, losing()), Sharp);
            share.steps.paused();
        }
        assert_eq!(share.looks(Sharp, losing(), [(); 2]), [Sharp, Smooth]);
    }

    #[test]
    fn it_goes_down_as_far_as_it_has_to_and_no_further_than_smooth() {
        let mut share = Share::of(FourK);
        share.looks(FourK, whole(), [(); 3]);
        assert_eq!(
            share.looks(FourK, losing(), [(); 7]),
            [FourK, Sharp, Sharp, Smooth, Smooth, Smooth, Smooth]
        );
    }
}
