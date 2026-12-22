//! The part of a display to send: where a drag or the arrow keys put the rectangle, in
//! the overlay's own points, and which pixels of the still that is. Pure sums, no
//! windows.

use gpui::{Bounds, Pixels, Point, Size, point, px, size};

/// A drag shorter than this either way is a click: nothing is chosen by it.
const SMALLEST_DRAG: Pixels = px(4.0);
/// What the arrow keys start from.
const FIRST: Size<Pixels> = Size {
    width: px(480.0),
    height: px(320.0),
};
/// The smallest the arrow keys make it.
const SMALLEST: Pixels = px(1.0);

/// Which way an arrow key points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// A rectangle of a still's own pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The rectangle between `from` and `to`, whichever way it was dragged, kept inside
/// `area`; `None` for a click.
pub(crate) fn dragged(
    from: Point<Pixels>,
    to: Point<Pixels>,
    area: Size<Pixels>,
) -> Option<Bounds<Pixels>> {
    let inside = |p: Point<Pixels>| {
        point(
            p.x.max(px(0.0)).min(area.width),
            p.y.max(px(0.0)).min(area.height),
        )
    };
    let (from, to) = (inside(from), inside(to));
    let chosen = Bounds::from_corners(
        point(from.x.min(to.x), from.y.min(to.y)),
        point(from.x.max(to.x), from.y.max(to.y)),
    );
    (chosen.size.width >= SMALLEST_DRAG && chosen.size.height >= SMALLEST_DRAG).then_some(chosen)
}

/// What the first arrow key puts in the middle of `area`.
pub(crate) fn in_the_middle(area: Size<Pixels>) -> Bounds<Pixels> {
    let half = size(area.width / 2.0, area.height / 2.0);
    Bounds::centered_at(point(half.width, half.height), FIRST.min(&half))
}

/// `chosen` moved by `step`, as far as `area`'s edge.
pub(crate) fn moved(
    chosen: Bounds<Pixels>,
    way: Way,
    step: Pixels,
    area: Size<Pixels>,
) -> Bounds<Pixels> {
    let by = match way {
        Way::Left => point(-step, px(0.0)),
        Way::Right => point(step, px(0.0)),
        Way::Up => point(px(0.0), -step),
        Way::Down => point(px(0.0), step),
    };
    let to = chosen.origin + by;
    let last = point(
        area.width - chosen.size.width,
        area.height - chosen.size.height,
    );
    Bounds::new(
        point(to.x.min(last.x).max(px(0.0)), to.y.min(last.y).max(px(0.0))),
        chosen.size,
    )
}

/// `chosen` with its right or bottom edge moved by `step`: as far as `area`'s edge, and
/// never to nothing.
pub(crate) fn resized(
    chosen: Bounds<Pixels>,
    way: Way,
    step: Pixels,
    area: Size<Pixels>,
) -> Bounds<Pixels> {
    let (width, height) = (chosen.size.width, chosen.size.height);
    let (width, height) = match way {
        Way::Left => (width - step, height),
        Way::Right => (width + step, height),
        Way::Up => (width, height - step),
        Way::Down => (width, height + step),
    };
    let room = point(area.width - chosen.origin.x, area.height - chosen.origin.y);
    Bounds::new(
        chosen.origin,
        size(
            width.min(room.x).max(SMALLEST),
            height.min(room.y).max(SMALLEST),
        ),
    )
}

/// The pixels of a `still` (width, height) under `chosen`, on an overlay of `area` that
/// shows all of it. From the two sizes, never a scale factor, so it's exact at any
/// scaling.
pub(crate) fn crop(chosen: Bounds<Pixels>, area: Size<Pixels>, still: (u32, u32)) -> Crop {
    // From `start` to `end` of a side `points` long and `pixels` wide: at least one.
    let side = |start: Pixels, end: Pixels, points: Pixels, pixels: u32| {
        let at = |p: Pixels| (f64::from(p / points) * f64::from(pixels)).round() as u32;
        let from = at(start).min(pixels.saturating_sub(1));
        (from, at(end).clamp(from + 1, pixels.max(from + 1)) - from)
    };
    let (x, width) = side(chosen.left(), chosen.right(), area.width, still.0);
    let (y, height) = side(chosen.top(), chosen.bottom(), area.height, still.1);
    Crop {
        x,
        y,
        width,
        height,
    }
}

/// All of a `still`.
pub(crate) fn whole(still: (u32, u32)) -> Crop {
    Crop {
        x: 0,
        y: 0,
        width: still.0,
        height: still.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Size<Pixels> = Size {
        width: px(1000.0),
        height: px(600.0),
    };

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn a_drag_makes_the_same_rectangle_in_every_direction() {
        let (a, b) = (point(px(100.0), px(50.0)), point(px(300.0), px(200.0)));
        let (c, d) = (point(px(300.0), px(50.0)), point(px(100.0), px(200.0)));
        for (from, to) in [(a, b), (b, a), (c, d), (d, c)] {
            assert_eq!(
                dragged(from, to, AREA),
                Some(rect(100.0, 50.0, 200.0, 150.0))
            );
        }
    }

    #[test]
    fn a_drag_past_the_edge_stops_at_it() {
        let from = point(px(900.0), px(500.0));
        let past = dragged(from, point(px(4000.0), px(4000.0)), AREA);
        assert_eq!(past, Some(rect(900.0, 500.0, 100.0, 100.0)));
        let before = dragged(from, point(px(-50.0), px(-1.0)), AREA);
        assert_eq!(before, Some(rect(0.0, 0.0, 900.0, 500.0)));
    }

    #[test]
    fn a_click_chooses_nothing() {
        let at = point(px(10.0), px(10.0));
        assert_eq!(dragged(at, at, AREA), None);
        assert_eq!(dragged(at, point(px(12.0), px(300.0)), AREA), None);
    }

    #[test]
    fn arrow_keys_move_it_and_stop_at_every_edge() {
        let start = in_the_middle(AREA);
        assert_eq!(start.center(), point(px(500.0), px(300.0)));
        assert_eq!(
            moved(start, Way::Right, px(10.0), AREA).origin.x,
            start.origin.x + px(10.0)
        );
        for (way, edge) in [
            (Way::Left, rect(0.0, 5.0, 50.0, 40.0)),
            (Way::Right, rect(950.0, 5.0, 50.0, 40.0)),
            (Way::Up, rect(5.0, 0.0, 50.0, 40.0)),
            (Way::Down, rect(5.0, 560.0, 50.0, 40.0)),
        ] {
            let near = moved(edge, opposite(way), px(5.0), AREA);
            assert_ne!(near, edge);
            assert_eq!(moved(near, way, px(10.0), AREA), edge, "{way:?}");
        }
    }

    fn opposite(way: Way) -> Way {
        match way {
            Way::Left => Way::Right,
            Way::Right => Way::Left,
            Way::Up => Way::Down,
            Way::Down => Way::Up,
        }
    }

    #[test]
    fn shift_and_arrows_resize_it_between_one_point_and_the_edge() {
        let r = rect(980.0, 580.0, 10.0, 10.0);
        assert_eq!(
            resized(r, Way::Right, px(100.0), AREA),
            rect(980.0, 580.0, 20.0, 10.0)
        );
        assert_eq!(
            resized(r, Way::Down, px(100.0), AREA),
            rect(980.0, 580.0, 10.0, 20.0)
        );
        assert_eq!(
            resized(r, Way::Left, px(100.0), AREA),
            rect(980.0, 580.0, 1.0, 10.0)
        );
        assert_eq!(
            resized(r, Way::Up, px(4.0), AREA),
            rect(980.0, 580.0, 10.0, 6.0)
        );
    }

    #[test]
    fn it_starts_smaller_on_a_small_display() {
        let small = size(px(200.0), px(100.0));
        let start = in_the_middle(small);
        assert!(start.size.width <= small.width && start.size.height <= small.height);
        assert_eq!(start.center(), point(px(100.0), px(50.0)));
    }

    #[test]
    fn a_crop_is_exact_at_every_scaling() {
        let chosen = rect(100.0, 50.0, 200.0, 150.0);
        for (still, expected) in [
            ((1000, 600), (100, 50, 200, 150)),
            ((1500, 900), (150, 75, 300, 225)),
            ((2000, 1200), (200, 100, 400, 300)),
        ] {
            let c = crop(chosen, AREA, still);
            assert_eq!((c.x, c.y, c.width, c.height), expected, "{still:?}");
        }
    }

    #[test]
    fn a_crop_never_leaves_the_still_and_is_never_empty() {
        // A window a hair larger than its still says, as rounding can leave it.
        let c = crop(rect(999.9, 599.9, 0.1, 0.1), AREA, (1000, 600));
        assert_eq!((c.x, c.y, c.width, c.height), (999, 599, 1, 1));
        let all = crop(rect(0.0, 0.0, 1000.0, 600.0), AREA, (1333, 801));
        assert_eq!(all, whole((1333, 801)));
    }
}
