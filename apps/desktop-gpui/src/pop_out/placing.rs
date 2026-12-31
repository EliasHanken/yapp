//! Where a popped-out tile stands, worked out without a window: its size, the corner of
//! a display it snaps to, how several share one corner, and how wide it gets while its
//! inner corner is dragged. All in points, counted from the top left of the main display,
//! as GPUI counts.

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use yapp_client_core::Corner;

/// How far a tile stays from the edges of its display, and from the next tile in its
/// corner.
pub(crate) const GAP: f32 = 16.0;

/// How wide a tile may be. The narrowest still has room for its own menu
/// (`ui::menu`'s rows are 200 wide). A share gets as wide as its display ([`widest`]).
pub(crate) const NARROWEST: f32 = 208.0;
pub(crate) const WIDEST: f32 = 640.0;

/// What one press of + or - changes its width by.
pub(crate) const STEP: f32 = 48.0;

/// The size of a tile `width` wide: 16:9, as a picture on the stage is.
pub(crate) fn shape(width: f32) -> Size<Pixels> {
    let width = width.round();
    size(px(width), px((width * 9.0 / 16.0).round()))
}

/// The size of a person's tile asked to be `width` wide, within the limits.
pub(crate) fn tile_size(width: f32) -> Size<Pixels> {
    shape(fitting(width, WIDEST))
}

/// `width`, no narrower than a tile may be and no wider than `widest`.
pub(crate) fn fitting(width: f32, widest: f32) -> f32 {
    width.clamp(NARROWEST, widest.max(NARROWEST)).round()
}

/// How wide the tile of a share, or of a person, gets on a display with `room`. What someone
/// shares is there to be read: as large as the display lets it, with [`GAP`] around it.
pub(crate) fn widest(share: bool, room: Bounds<Pixels>) -> f32 {
    if !share {
        return WIDEST;
    }
    let free = |side: Pixels| f32::from(side) - 2.0 * GAP;
    let high = free(room.size.height) * 16.0 / 9.0;
    free(room.size.width).min(high).floor().max(NARROWEST)
}

/// Where tiles of `sizes` stand in `corner` of `room` (what a display has free), in the
/// order they were popped out: the first in the corner, each next one beside it up or
/// down the edge, with [`GAP`] around every one. One that would pass the far edge starts a
/// column beside those, and where there's no room for that either it stays on the display,
/// over the one before it.
pub(crate) fn stacked(
    room: Bounds<Pixels>,
    corner: Corner,
    sizes: &[Size<Pixels>],
) -> Vec<Bounds<Pixels>> {
    let gap = px(GAP);
    let (left, top) = sides(corner);
    let mut taken = gap;
    // Where the column begins, and how wide it is so far.
    let (mut aside, mut column) = (gap, px(0.0));
    sizes
        .iter()
        .map(|tile| {
            let is_full = taken > gap && taken + tile.height + gap > room.size.height;
            let beside = aside + column + gap;
            if is_full && beside + tile.width + gap <= room.size.width {
                (aside, column, taken) = (beside, px(0.0), gap);
            }
            column = column.max(tile.width);
            let x = match left {
                true => room.left() + aside,
                false => room.right() - aside - tile.width,
            };
            let furthest = (room.size.height - gap - tile.height).max(gap);
            let from_edge = taken.min(furthest);
            let y = match top {
                true => room.top() + from_edge,
                false => room.bottom() - from_edge - tile.height,
            };
            taken += tile.height + gap;
            Bounds::new(point(x, y), *tile)
        })
        .collect()
}

/// The corner after `corner`, clockwise round the display, and whether that was the last
/// of them: from [`Corner::BottomRight`], where the first tile opens, round to it again.
pub(crate) fn next_corner(corner: Corner) -> (Corner, bool) {
    match corner {
        Corner::BottomRight => (Corner::BottomLeft, false),
        Corner::BottomLeft => (Corner::TopLeft, false),
        Corner::TopLeft => (Corner::TopRight, false),
        Corner::TopRight => (Corner::BottomRight, true),
    }
}

/// Whether `corner` is on the left, and at the top.
fn sides(corner: Corner) -> (bool, bool) {
    match corner {
        Corner::TopLeft => (true, true),
        Corner::TopRight => (false, true),
        Corner::BottomLeft => (true, false),
        Corner::BottomRight => (false, false),
    }
}

/// Where the parts of a tile standing in `corner` are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Parts {
    /// The corner that sizes it, the one toward the middle of the display: on the left,
    /// and at the top.
    pub sizing: (bool, bool),
    /// The buttons are along the top: on the left there.
    pub buttons_left: bool,
    /// The name is along the bottom: on the right there.
    pub name_right: bool,
}

/// [`Parts`] for a tile in `corner`: its buttons and its name keep to the right and the
/// left, but for the one the sizing corner would be under.
pub(crate) fn parts(corner: Corner) -> Parts {
    let (left, top) = sides(corner);
    let (sizing_left, sizing_top) = (!left, !top);
    Parts {
        sizing: (sizing_left, sizing_top),
        buttons_left: sizing_top && !sizing_left,
        name_right: sizing_left && !sizing_top,
    }
}

/// The corner of `room` a tile let go at `tile` snaps to: the one its middle is nearest.
pub(crate) fn nearest_corner(room: Bounds<Pixels>, tile: Bounds<Pixels>) -> Corner {
    let (middle, of_room) = (tile.center(), room.center());
    match (middle.x < of_room.x, middle.y < of_room.y) {
        (true, true) => Corner::TopLeft,
        (false, true) => Corner::TopRight,
        (true, false) => Corner::BottomLeft,
        (false, false) => Corner::BottomRight,
    }
}

/// Which of the displays (each with all of its bounds) a tile let go at `tile` is on: the
/// one holding its middle, or else the one nearest to it. None without a display.
pub(crate) fn display_of<D: Copy>(
    displays: &[(D, Bounds<Pixels>)],
    tile: Bounds<Pixels>,
) -> Option<D> {
    let middle = tile.center();
    let away = |bounds: &Bounds<Pixels>| {
        let beside =
            |at: Pixels, from: Pixels, to: Pixels| f32::from((from - at).max(at - to)).max(0.0);
        let x = beside(middle.x, bounds.left(), bounds.right());
        let y = beside(middle.y, bounds.top(), bounds.bottom());
        x * x + y * y
    };
    displays
        .iter()
        .min_by(|a, b| away(&a.1).total_cmp(&away(&b.1)))
        .map(|(display, _)| *display)
}

/// How wide a tile in `corner` is asked to be while its inner corner (the one toward the
/// middle of the display) is dragged: it was `width` wide when the pointer took hold at
/// `from`, and the pointer is at `to` now. It follows the pointer sideways or, in the
/// tile's shape, up and down, whichever it moved more. [`fitting`] keeps it within the
/// limits.
pub(crate) fn dragged_width(
    corner: Corner,
    width: f32,
    from: Point<Pixels>,
    to: Point<Pixels>,
) -> f32 {
    let (left, top) = sides(corner);
    let toward_middle = |moved: Pixels, from_near_side: bool| match from_near_side {
        true => f32::from(moved),
        false => -f32::from(moved),
    };
    let across = toward_middle(to.x - from.x, left);
    let along = toward_middle(to.y - from.y, top) * 16.0 / 9.0;
    width
        + if across.abs() >= along.abs() {
            across
        } else {
            along
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Corner; 4] = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];

    /// A second display to the right of the first, a little lower: nothing starts at 0.
    fn room() -> Bounds<Pixels> {
        Bounds::new(point(px(1512.0), px(40.0)), size(px(2560.0), px(1400.0)))
    }

    fn at(x: f32, y: f32, tile: Size<Pixels>) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), tile)
    }

    #[test]
    fn a_tile_keeps_the_shape_of_a_picture_between_its_limits() {
        assert_eq!(tile_size(320.0), size(px(320.0), px(180.0)));
        assert_eq!(tile_size(10.0), size(px(208.0), px(117.0)), "no narrower");
        assert_eq!(tile_size(5000.0), size(px(640.0), px(360.0)), "no wider");
        assert_eq!(tile_size(400.4), size(px(400.0), px(225.0)), "whole points");
    }

    #[test]
    fn a_tile_stands_in_its_corner_with_the_same_gap_to_both_edges() {
        let tile = tile_size(320.0);
        let room = room();
        for corner in ALL {
            let [stood] = stacked(room, corner, &[tile])[..] else {
                panic!("one tile, one place")
            };
            assert_eq!(stood.size, tile);
            let to_edges = [
                stood.left() - room.left(),
                room.right() - stood.right(),
                stood.top() - room.top(),
                room.bottom() - stood.bottom(),
            ];
            let near = to_edges.iter().filter(|gap| **gap == px(GAP)).count();
            assert_eq!(near, 2, "{corner:?}: {to_edges:?}");
            assert_eq!(nearest_corner(room, stood), corner, "and it is that corner");
        }
    }

    #[test]
    fn tiles_in_one_corner_line_up_along_the_edge_with_the_gap_between() {
        let (small, big) = (tile_size(208.0), tile_size(400.0));
        let room = room();
        let bottom = stacked(room, Corner::BottomRight, &[small, big, small]);
        assert_eq!(bottom[0].bottom(), room.bottom() - px(GAP));
        assert_eq!(
            bottom[1].bottom(),
            bottom[0].top() - px(GAP),
            "the next one above it"
        );
        assert_eq!(bottom[2].bottom(), bottom[1].top() - px(GAP));
        assert!(
            bottom
                .iter()
                .all(|tile| tile.right() == room.right() - px(GAP))
        );
        let top = stacked(room, Corner::TopLeft, &[small, big]);
        assert_eq!(top[0].top(), room.top() + px(GAP));
        assert_eq!(
            top[1].top(),
            top[0].bottom() + px(GAP),
            "the next one below it"
        );
        assert!(top.iter().all(|tile| tile.left() == room.left() + px(GAP)));
    }

    #[test]
    fn more_tiles_than_a_display_is_high_all_stay_on_it() {
        let low = Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(720.0)));
        let tile = tile_size(640.0);
        for corner in ALL {
            for stood in stacked(low, corner, &[tile; 4]) {
                assert!(stood.top() >= low.top() && stood.bottom() <= low.bottom());
                assert!(stood.left() >= low.left() && stood.right() <= low.right());
            }
        }
    }

    #[test]
    fn a_share_gets_as_large_as_its_display_and_a_camera_doesnt() {
        assert_eq!(widest(false, room()), WIDEST);
        // As wide as there's room, or as high.
        let wide = Bounds::new(point(px(0.0), px(25.0)), size(px(1440.0), px(875.0)));
        assert_eq!(widest(true, wide), 1408.0);
        let low = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(900.0)));
        assert_eq!(widest(true, low), 1543.0);
        for room in [wide, low] {
            let [stood] = stacked(room, Corner::TopLeft, &[shape(widest(true, room))])[..] else {
                panic!("one tile, one place")
            };
            assert!(stood.right() <= room.right() && stood.bottom() <= room.bottom());
        }
        assert_eq!(fitting(5000.0, 1408.0), 1408.0);
        assert_eq!(fitting(10.0, 1408.0), NARROWEST);
    }

    #[test]
    fn a_tile_with_no_room_along_the_edge_goes_beside_the_others() {
        let room = Bounds::new(point(px(0.0), px(25.0)), size(px(1440.0), px(875.0)));
        let sizes = [shape(640.0), shape(640.0), shape(320.0)];
        for corner in ALL {
            let stood = stacked(room, corner, &sizes);
            for (i, tile) in stood.iter().enumerate() {
                let others = stood[..i].iter();
                assert!(others.clone().all(|o| !o.intersects(tile)), "{corner:?}");
            }
            assert_eq!(nearest_corner(room, stood[0]), corner);
            assert!(stood.iter().all(|tile| tile.left() >= room.left()));
            assert!(stood.iter().all(|tile| tile.right() <= room.right()));
        }
    }

    #[test]
    fn a_tile_let_go_snaps_to_the_corner_its_middle_is_nearest() {
        let tile = tile_size(320.0);
        let room = room();
        // Its middle just left of and above the display's.
        let middle = room.center();
        let let_go = at(
            f32::from(middle.x) - 170.0,
            f32::from(middle.y) - 100.0,
            tile,
        );
        assert_eq!(nearest_corner(room, let_go), Corner::TopLeft);
        let let_go = at(
            f32::from(middle.x) - 150.0,
            f32::from(middle.y) - 80.0,
            tile,
        );
        assert_eq!(nearest_corner(room, let_go), Corner::BottomRight);
        // Half off the display, bottom left.
        let let_go = at(1400.0, 1380.0, tile);
        assert_eq!(nearest_corner(room, let_go), Corner::BottomLeft);
    }

    #[test]
    fn a_tile_is_on_the_display_that_holds_its_middle() {
        let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(1512.0), px(982.0)));
        let displays = [(1, laptop), (2, room())];
        let tile = tile_size(320.0);
        assert_eq!(display_of(&displays, at(100.0, 100.0, tile)), Some(1));
        // Dragged across the line between them: most of it on the second.
        assert_eq!(display_of(&displays, at(1400.0, 300.0, tile)), Some(2));
        assert_eq!(display_of(&displays, at(1300.0, 300.0, tile)), Some(1));
        // Let go where no display is (below the laptop's): the nearest one.
        assert_eq!(display_of(&displays, at(200.0, 1200.0, tile)), Some(1));
        assert_eq!(display_of::<u8>(&[], at(0.0, 0.0, tile)), None);
    }

    #[test]
    fn dragging_the_inner_corner_makes_it_wider_or_narrower_by_as_much() {
        let held = point(px(2000.0), px(700.0));
        let moved = |x: f32, y: f32| point(held.x + px(x), held.y + px(y));
        for corner in ALL {
            let (left, top) = sides(corner);
            // Toward the middle of the display is away from the tile's own corner.
            let (out, down) = (if left { 1.0 } else { -1.0 }, if top { 1.0 } else { -1.0 });
            let width =
                |x: f32, y: f32| dragged_width(corner, 320.0, held, moved(x * out, y * down));
            assert_eq!(width(0.0, 0.0), 320.0, "{corner:?}: held still");
            assert_eq!(width(80.0, 0.0), 400.0, "{corner:?}: sideways");
            assert_eq!(width(0.0, 45.0), 400.0, "{corner:?}: 45 along is 80 across");
            assert_eq!(
                width(-80.0, 0.0),
                240.0,
                "{corner:?}: back toward its corner"
            );
            assert_eq!(
                width(-80.0, 9.0),
                240.0,
                "{corner:?}: the way it moved more"
            );
            assert_eq!(width(10.0, -45.0), 240.0, "{corner:?}: likewise");
            assert_eq!(tile_size(width(-900.0, 0.0)), tile_size(NARROWEST));
            assert_eq!(tile_size(width(900.0, 900.0)), tile_size(WIDEST));
        }
    }

    #[test]
    fn nothing_on_a_tile_is_under_its_sizing_corner() {
        for corner in [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ] {
            let parts = parts(corner);
            let (sizing_left, sizing_top) = parts.sizing;
            let (at_left, at_top) = sides(corner);
            assert_eq!(
                (sizing_left, sizing_top),
                (!at_left, !at_top),
                "toward the middle"
            );
            match sizing_top {
                true => assert_ne!(parts.buttons_left, sizing_left, "{corner:?}: the buttons"),
                false => assert_ne!(parts.name_right, !sizing_left, "{corner:?}: the name"),
            }
        }
    }
}
