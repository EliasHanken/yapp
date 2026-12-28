//! Where a scrollbar's handle is and what dragging it means, in numbers alone.

/// The smallest a handle gets: any smaller is hard to hit.
const SMALLEST: f32 = 28.0;

/// How much there is before and after what's seen, both in the same unit: pixels where they're
/// known, rows where heights are only guesses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Extent {
    pub before: f32,
    pub after: f32,
    /// How much of everything is seen at once, from 0 to 1.
    pub share: f32,
}

/// The handle along its track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Handle {
    pub top: f32,
    pub length: f32,
}

impl Extent {
    /// How far along it is: 0 at its beginning, 1 at its end.
    pub(super) fn at(&self) -> f32 {
        match self.before + self.after {
            all if all > 0.0 => (self.before / all).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// The handle on a track this long.
    pub(super) fn handle(&self, track: f32) -> Handle {
        let smallest = SMALLEST.min(track / 2.0);
        let length = (track * self.share).clamp(smallest, track);
        Handle {
            top: (track - length) * self.at(),
            length,
        }
    }

    /// What's before what's seen once the handle has been moved from `from`, which stands for
    /// where it is now, `to` another place, both as [`Self::at`].
    ///
    /// Up, it takes its part of what's before, and down, of what's after. So both ends are
    /// always reached, and up never goes down, also when what's there has grown or turned out
    /// higher than guessed since the drag began.
    pub(super) fn moved(&self, from: f32, to: f32) -> f32 {
        let to = to.clamp(0.0, 1.0);
        if to < from {
            self.before * to / from
        } else if to > from {
            self.before + self.after * (to - from) / (1.0 - from)
        } else {
            self.before
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extent(before: f32, seen: f32, after: f32) -> Extent {
        Extent {
            before,
            after,
            share: seen / (before + seen + after),
        }
    }

    #[test]
    fn the_handle_is_as_much_of_the_track_as_is_seen() {
        let handle = |before, after| extent(before, 100.0, after).handle(200.0);
        let (top, length) = (0.0, 50.0);
        assert_eq!(handle(0.0, 300.0), Handle { top, length });
        assert_eq!(handle(300.0, 0.0), Handle { top: 150.0, length });
        assert_eq!(handle(150.0, 150.0), Handle { top: 75.0, length });
    }

    #[test]
    fn the_handle_never_gets_too_small_and_still_reaches_both_ends() {
        let handle = |before, after| extent(before, 100.0, after).handle(200.0);
        let long = handle(0.0, 1e6);
        assert_eq!((long.top, long.length), (0.0, SMALLEST));
        let end = handle(1e6, 0.0);
        assert_eq!(end.top + end.length, 200.0);
        // On a very short track it leaves room to move in.
        assert_eq!(extent(0.0, 1.0, 99.0).handle(40.0).length, 20.0);
    }

    #[test]
    fn a_moved_handle_goes_where_it_says() {
        let here = extent(150.0, 100.0, 150.0);
        for to in [0.0, 0.2, 0.5, 0.9, 1.0] {
            assert!((here.moved(0.5, to) - 300.0 * to).abs() < 0.001, "{to}");
        }
        assert_eq!(here.moved(0.5, -3.0), 0.0);
        assert_eq!(here.moved(0.5, 7.0), 300.0);
        // From either end too, where there's nothing on one side.
        assert_eq!(extent(0.0, 100.0, 300.0).moved(0.0, 0.5), 150.0);
        assert_eq!(extent(300.0, 100.0, 0.0).moved(1.0, 0.5), 150.0);
    }
}
