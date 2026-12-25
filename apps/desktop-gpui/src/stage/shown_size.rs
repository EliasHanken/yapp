//! How big a tile of your call is, as it's told to what sends its picture: cameras come in
//! the layer that fits it, and your own camera and share are drawn for you at that size.
//! The first size is told at once. After that a new one is told only once it has rested
//! for a moment, so dragging the window's edge doesn't ask for another picture with every
//! frame.

use std::time::{Duration, Instant};

use super::TileSize;

/// How long a new size has to stay before it's told.
const REST: Duration = Duration::from_millis(300);

/// A tile's size in whole points: less than that is no other picture.
type Points = (u32, u32);

#[derive(Debug, Default)]
pub(crate) struct ShownSize {
    told: Option<Points>,
    /// What the tiles are now, if that's something else, and since when.
    resting: Option<(Points, Instant)>,
}

/// What to do about the size just seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// It's what was told.
    Same,
    /// It's what's told from now on: say so.
    Tell,
    /// It hasn't rested yet: look again in this long.
    Wait(Duration),
}

impl ShownSize {
    /// What was told last, in points.
    pub(crate) fn told(&self) -> Option<(f32, f32)> {
        self.told.map(|(wide, high)| (wide as f32, high as f32))
    }

    /// The tiles are `size` at `now`.
    pub(crate) fn see(&mut self, size: TileSize, now: Instant) -> Next {
        let size = (size.width.round() as u32, size.height.round() as u32);
        if self.told == Some(size) {
            self.resting = None;
            return Next::Same;
        }
        if self.told.is_none() {
            return self.tell(size);
        }
        let since = match self.resting {
            Some((resting, since)) if resting == size => since,
            _ => now,
        };
        self.resting = Some((size, since));
        match REST.checked_sub(now.saturating_duration_since(since)) {
            Some(left) if !left.is_zero() => Next::Wait(left),
            _ => self.tell(size),
        }
    }

    fn tell(&mut self, size: Points) -> Next {
        self.told = Some(size);
        self.resting = None;
        Next::Tell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(width: f32, height: f32) -> TileSize {
        TileSize { width, height }
    }

    #[test]
    fn the_first_size_is_told_at_once_and_a_new_one_once_it_rests() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut shown = ShownSize::default();
        assert_eq!(shown.told(), None);
        assert_eq!(shown.see(tile(311.0, 175.0), t), Next::Tell);
        assert_eq!(shown.told(), Some((311.0, 175.0)));
        assert_eq!(
            shown.see(tile(311.2, 175.1), at(16)),
            Next::Same,
            "no other picture"
        );

        // The window's edge is dragged: nothing is told while the size keeps changing.
        let wait = |ms| Next::Wait(Duration::from_millis(ms));
        assert_eq!(shown.see(tile(320.0, 180.0), at(100)), wait(300));
        assert_eq!(shown.see(tile(340.0, 191.0), at(200)), wait(300));
        assert_eq!(shown.see(tile(340.0, 191.0), at(400)), wait(100));
        assert_eq!(shown.told(), Some((311.0, 175.0)), "still the old one");
        assert_eq!(shown.see(tile(340.0, 191.0), at(500)), Next::Tell);
        assert_eq!(shown.told(), Some((340.0, 191.0)));
        assert_eq!(shown.see(tile(340.0, 191.0), at(516)), Next::Same);
    }

    #[test]
    fn a_size_that_comes_back_before_it_was_told_is_no_change() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut shown = ShownSize::default();
        shown.see(tile(311.0, 175.0), t);
        assert!(matches!(
            shown.see(tile(400.0, 225.0), at(100)),
            Next::Wait(_)
        ));
        assert_eq!(shown.see(tile(311.0, 175.0), at(200)), Next::Same);
        // And the other one starts to rest anew.
        let again = shown.see(tile(400.0, 225.0), at(350));
        assert_eq!(again, Next::Wait(Duration::from_millis(300)));
    }
}
