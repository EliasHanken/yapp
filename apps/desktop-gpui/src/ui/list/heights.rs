//! Which rows of a long list are in sight. Every row's height is known, so the others needn't be
//! drawn: an empty space as high as they are stands in for them, and the scrollbar is right.

use std::ops::Range;

/// So much over and under what's in sight is drawn too, so that nothing is missing as it moves.
const MORE: f32 = 200.0;
/// The row the keys go to isn't put right at the edge.
const ROOM: f32 = 4.0;

/// How high the rows of a list are, from the top down.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Heights {
    /// Where each ends.
    ends: Vec<f32>,
}

impl Heights {
    pub(crate) fn new(each: impl IntoIterator<Item = f32>) -> Heights {
        let mut end = 0.0;
        let ends = each.into_iter().map(|height| {
            end += height;
            end
        });
        Heights {
            ends: ends.collect(),
        }
    }

    /// How high they are together.
    pub(crate) fn all(&self) -> f32 {
        self.ends.last().copied().unwrap_or(0.0)
    }

    /// How high the first `n` are.
    fn before(&self, n: usize) -> f32 {
        match n.checked_sub(1) {
            Some(last) => self.ends.get(last).copied().unwrap_or(self.all()),
            None => 0.0,
        }
    }

    /// How high the rows in `range` are together.
    pub(crate) fn of(&self, range: Range<usize>) -> f32 {
        self.before(range.end) - self.before(range.start)
    }

    /// The row that's `down` from the top.
    pub(crate) fn at(&self, down: f32) -> Option<usize> {
        let row = self.ends.partition_point(|end| *end <= down);
        (down >= 0.0 && row < self.ends.len()).then_some(row)
    }

    /// The rows to draw in a list that's `seen` high and scrolled down by `down`.
    pub(crate) fn in_sight(&self, down: f32, seen: f32) -> Range<usize> {
        // What was longer a moment ago may be scrolled further than it is now.
        let top = down.min(self.all() - seen).max(0.0);
        let first = self.ends.partition_point(|end| *end <= top - MORE);
        let started = |ix: &usize| self.before(*ix) < top + seen + MORE;
        let last = (first..self.ends.len()).take_while(started).last();
        first..last.map_or(first, |ix| ix + 1)
    }

    /// How far down to scroll a list that's `seen` high and at `down`, for `rows` to be in sight;
    /// `None` if they are. It's one row, or with the name over it if it's the first of a group.
    pub(crate) fn to_show(&self, rows: Range<usize>, down: f32, seen: f32) -> Option<f32> {
        let (top, bottom) = (self.before(rows.start) - ROOM, self.before(rows.end) + ROOM);
        match (top < down, bottom > down + seen) {
            (true, _) => Some(top.max(0.0)).filter(|to| *to != down),
            (_, true) => Some((bottom - seen).min(self.all() - seen).max(0.0)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_draws_whats_in_sight_and_a_little_more() {
        let rows = Heights::new([32.0; 1000]);
        assert_eq!(rows.all(), 32_000.0);
        assert_eq!(rows.in_sight(0.0, 320.0), 0..17);
        let middle = rows.in_sight(16_000.0, 320.0);
        assert!(middle.start < 500 && middle.end > 510 && middle.len() < 25);
        // The rest is as high as the rows that aren't drawn.
        let rest = rows.of(0..middle.start) + rows.of(middle.end..1000);
        assert_eq!(rest + rows.of(middle), rows.all());
        assert_eq!(rows.in_sight(31_680.0, 320.0).end, 1000);
    }

    #[test]
    fn a_list_that_got_shorter_isnt_empty() {
        let rows = Heights::new([32.0; 3]);
        assert_eq!(rows.in_sight(20_000.0, 320.0), 0..3);
        assert_eq!(Heights::default().in_sight(50.0, 320.0), 0..0);
    }

    #[test]
    fn the_row_the_keys_go_to_is_brought_into_sight_and_no_further() {
        let rows = Heights::new([32.0; 100]);
        let to = |ix: usize, down| rows.to_show(ix..ix + 1, down, 320.0);
        assert_eq!(to(3, 0.0), None);
        // Under what's seen, then over it.
        assert_eq!(to(10, 0.0), Some(36.0));
        assert_eq!(to(5, 1000.0), Some(156.0));
        // The first and the last to the very edge.
        assert_eq!(to(0, 100.0), Some(0.0));
        assert_eq!(to(0, 0.0), None);
        assert_eq!(to(99, 0.0), Some(2880.0));
        assert_eq!(rows.to_show(1..3, 40.0, 320.0), Some(28.0));
    }
}
