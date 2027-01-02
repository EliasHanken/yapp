//! The way round a box with round corners.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use gpui::{Bounds, Pixels, Point, point, px};

/// The edge of a box with round corners, from the left end of its top clockwise.
#[derive(Clone, Copy)]
pub(super) struct Edge {
    pub(super) around: Bounds<Pixels>,
    pub(super) round: f32,
}

impl Edge {
    pub(super) fn new(around: Bounds<Pixels>, round: f32) -> Self {
        let most = f32::from(around.size.width.min(around.size.height)) / 2.0;
        Edge {
            around,
            round: round.clamp(0.1, most.max(0.1)),
        }
    }

    /// The same, `deep` inside.
    pub(super) fn under(self, deep: f32) -> Self {
        Edge::new(self.around.dilate(px(-deep)), self.round - deep)
    }

    /// `at`, or as near to it as is `deep` from the left and the right, and how deep that is from
    /// the nearer one.
    pub(super) fn between_sides(self, at: Point<Pixels>, deep: f32) -> (Point<Pixels>, f32) {
        let inside = self.around.dilate(px(-deep));
        let right = inside.right().max(inside.left());
        let at = point(at.x.clamp(inside.left(), right), at.y);
        let deep = (at.x - self.around.left()).min(self.around.right() - at.x);
        (at, deep.into())
    }

    /// Its straight parts, across and down, and one corner.
    fn parts(self) -> [f32; 3] {
        let straight = |side: Pixels| (f32::from(side) - 2.0 * self.round).max(0.0);
        let size = self.around.size;
        let corner = self.round * FRAC_PI_2;
        [straight(size.width), straight(size.height), corner]
    }

    pub(super) fn long(self) -> f32 {
        let [across, down, corner] = self.parts();
        2.0 * (across + down) + 4.0 * corner
    }

    /// The place `along` the edge.
    pub(super) fn at(self, along: f32) -> Point<Pixels> {
        let [across, down, corner] = self.parts();
        let r = self.round;
        let (left, top) = (self.around.left().into(), self.around.top().into());
        let (left, top): (f32, f32) = (left, top);
        let (right, bottom) = (left + across + 2.0 * r, top + down + 2.0 * r);
        let turn = |x: f32, y: f32, from: f32, s: f32| {
            let a = from + s / r;
            (x + r * a.cos(), y + r * a.sin())
        };
        let mut s = along.rem_euclid(TAU * r + 2.0 * (across + down));
        let mut within = |part: f32| {
            let is_it = s < part;
            if !is_it {
                s -= part;
            }
            is_it.then_some(s)
        };
        let (x, y) = if let Some(s) = within(across) {
            (left + r + s, top)
        } else if let Some(s) = within(corner) {
            turn(right - r, top + r, -FRAC_PI_2, s)
        } else if let Some(s) = within(down) {
            (right, top + r + s)
        } else if let Some(s) = within(corner) {
            turn(right - r, bottom - r, 0.0, s)
        } else if let Some(s) = within(across) {
            (right - r - s, bottom)
        } else if let Some(s) = within(corner) {
            turn(left + r, bottom - r, FRAC_PI_2, s)
        } else if let Some(s) = within(down) {
            (left, bottom - r - s)
        } else {
            turn(left + r, top + r, PI, s)
        };
        point(px(x), px(y))
    }
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    /// Once round, always on the edge, with no gap where a corner begins.
    #[test]
    fn the_way_round_has_no_gaps() {
        let around = Bounds::new(point(px(10.0), px(20.0)), size(px(300.0), px(90.0)));
        for edge in [Edge::new(around, 20.0), Edge::new(around, 20.0).under(8.0)] {
            let step = 0.5;
            let many = (edge.long() / step) as usize;
            let mut before = edge.at(0.0);
            for i in 1..=many {
                let now = edge.at(i as f32 * step);
                let went = f32::from(now.x - before.x).hypot(f32::from(now.y - before.y));
                assert!(went < step + 0.01, "{went} at {i}");
                assert!(edge.around.dilate(px(0.01)).contains(&now));
                before = now;
            }
        }
    }
}
