//! Where a submenu goes beside its menu, and whether the pointer is on its way to it: plain
//! geometry, apart from drawing and time.
//!
//! On the way from a row to its submenu the pointer crosses the rows between. The safe
//! triangle, from where it left the row to the submenu's two near corners, says when it's
//! only crossing them.

use gpui::{Bounds, Pixels, Point, Size, bounds, point, px, size};

/// Room left between what floats and the window's edges.
pub(super) const MARGIN: Pixels = px(8.0);

/// How far a submenu reaches over its menu's edge, so there's no gap to cross.
const OVERLAP: Pixels = px(2.0);

/// What a menu has above its first row (its border and padding): that much higher than its
/// row, a submenu's first choice is level with it.
const ABOVE_FIRST: Pixels = px(5.0);

/// The triangle starts this far behind where the pointer was, so a hand that shakes a
/// little as it leaves is still inside.
const BEHIND: f32 = 4.0;

/// Which side of its menu a submenu is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Right,
    Left,
}

/// The side of `menu` with room for a submenu of `width` in a window this wide: the right,
/// if it can be. `only` is the side the menu itself is on, if it's a submenu: its own go on
/// that way, or they'd cover the one before.
pub(super) fn side_with_room(
    menu: Bounds<Pixels>,
    width: Pixels,
    window: Pixels,
    only: Option<Side>,
) -> Option<Side> {
    let has_room = |side: &Side| {
        let left = left_of(*side, menu, width);
        left >= MARGIN && left + width <= window - MARGIN
    };
    let sides = [Side::Right, Side::Left].into_iter();
    sides
        .filter(|side| only.is_none_or(|only| only == *side))
        .find(has_room)
}

fn left_of(side: Side, menu: Bounds<Pixels>, width: Pixels) -> Pixels {
    match side {
        Side::Right => menu.right() - OVERLAP,
        Side::Left => menu.left() - width + OVERLAP,
    }
}

/// Where a submenu of `its` size is, on `side` of `menu`: level with its row, whose top is at
/// `row`, or higher where the window ends.
pub(super) fn beside(
    side: Side,
    menu: Bounds<Pixels>,
    row: Pixels,
    its: Size<Pixels>,
    window: Size<Pixels>,
) -> Bounds<Pixels> {
    let inside = |at: Pixels, long: Pixels, window: Pixels| {
        at.min(window - MARGIN - long).max(MARGIN).round()
    };
    let origin = point(
        inside(left_of(side, menu, its.width), its.width, window.width),
        inside(row - ABOVE_FIRST, its.height, window.height),
    );
    bounds(origin, size(its.width, its.height))
}

/// Whether the pointer, which was at `last` and is at `now`, is on its way to `submenu` on
/// `side`: inside the safe triangle, and closer than before. `from` is its last place on the
/// submenu's row.
pub(crate) fn heads_for(
    from: Point<Pixels>,
    last: Point<Pixels>,
    now: Point<Pixels>,
    side: Side,
    submenu: Bounds<Pixels>,
) -> bool {
    // Along the way there, whichever side it's on.
    let along = |x: Pixels| match side {
        Side::Right => f32::from(x),
        Side::Left => -f32::from(x),
    };
    let edge = along(match side {
        Side::Right => submenu.left(),
        Side::Left => submenu.right(),
    });
    let start = along(from.x) - BEHIND;
    if along(now.x) <= along(last.x) || edge <= start {
        return false;
    }
    // How much of the way is done; past the edge it's as wide as the submenu.
    let done = ((along(now.x) - start) / (edge - start)).min(1.0);
    let towards = |corner: Pixels| from.y + (corner - from.y) * done;
    (0.0..=f32::INFINITY).contains(&done)
        && (towards(submenu.top())..=towards(submenu.bottom())).contains(&now.y)
}

/// The same for a `menu` over, under or beside where the pointer was last on what it belongs
/// to, which is `from`.
pub(super) fn heads_to(
    from: Point<Pixels>,
    last: Point<Pixels>,
    now: Point<Pixels>,
    menu: Bounds<Pixels>,
) -> bool {
    let over = from.y >= menu.bottom();
    if over || from.y <= menu.top() {
        // Turned on its side, over it is left of it.
        let turned = |at: Point<Pixels>| point(at.y, at.x);
        let side = if over { Side::Left } else { Side::Right };
        let lying = size(menu.size.height, menu.size.width);
        let lying = bounds(turned(menu.origin), lying);
        return heads_for(turned(from), turned(last), turned(now), side, lying);
    }
    let right = from.x <= menu.left();
    let side = if right { Side::Right } else { Side::Left };
    heads_for(from, last, now, side, menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn area(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        bounds(at(x, y), size(px(w), px(h)))
    }

    /// Beside a menu that ends at 200, from above the row at 100 to well below it.
    fn right() -> Bounds<Pixels> {
        area(198.0, 95.0, 200.0, 305.0)
    }

    /// Whether each step of `way`, from its first place on, heads for the submenu.
    fn steps(way: &[(f32, f32)], side: Side, submenu: Bounds<Pixels>) -> Vec<bool> {
        let from = at(way[0].0, way[0].1);
        let each = way.windows(2);
        each.map(|w| heads_for(from, at(w[0].0, w[0].1), at(w[1].0, w[1].1), side, submenu))
            .collect()
    }

    #[test]
    fn straight_across_heads_there() {
        let way = [
            (100.0, 110.0),
            (120.0, 110.0),
            (160.0, 110.0),
            (197.0, 110.0),
        ];
        assert_eq!(steps(&way, Side::Right, right()), [true; 3]);
    }

    #[test]
    fn steeply_down_and_up_head_there_as_long_as_its_corner_is() {
        // Down to its last row, over the rows between.
        let way = [
            (150.0, 110.0),
            (160.0, 160.0),
            (175.0, 240.0),
            (195.0, 370.0),
        ];
        assert_eq!(steps(&way, Side::Right, right()), [true; 3]);
        // Steeper than its lowest corner: to a row further down.
        let past = [(150.0, 110.0), (153.0, 200.0)];
        assert_eq!(steps(&past, Side::Right, right()), [false]);

        // The window ended below, so it's higher than its row.
        let higher = area(198.0, 20.0, 200.0, 305.0);
        let up = [
            (150.0, 300.0),
            (160.0, 250.0),
            (175.0, 170.0),
            (195.0, 50.0),
        ];
        assert_eq!(steps(&up, Side::Right, higher), [true; 3]);
        let past = [(150.0, 300.0), (153.0, 200.0)];
        assert_eq!(steps(&past, Side::Right, higher), [false]);
    }

    #[test]
    fn on_the_left_it_is_the_same_the_other_way() {
        let left = area(100.0, 95.0, 202.0, 305.0);
        let there = [
            (400.0, 110.0),
            (380.0, 150.0),
            (340.0, 220.0),
            (304.0, 350.0),
        ];
        assert_eq!(steps(&there, Side::Left, left), [true; 3]);
        let away = [(400.0, 110.0), (420.0, 130.0)];
        assert_eq!(steps(&away, Side::Left, left), [false]);
    }

    #[test]
    fn leaving_and_coming_back_counts_from_where_it_comes_back() {
        let way = [
            (100.0, 110.0),
            (120.0, 140.0),
            (118.0, 200.0),
            (110.0, 260.0),
            (150.0, 220.0),
            (190.0, 230.0),
        ];
        let heads = steps(&way, Side::Right, right());
        assert_eq!(heads, [true, false, false, true, true]);
    }

    #[test]
    fn one_big_step_is_as_good_as_many() {
        for y in [100.0, 110.0, 390.0] {
            assert_eq!(
                steps(&[(20.0, 110.0), (197.0, y)], Side::Right, right()),
                [true]
            );
        }
        // Right over the edge, or past the menus altogether.
        assert_eq!(
            steps(&[(20.0, 110.0), (260.0, 300.0)], Side::Right, right()),
            [true]
        );
        assert_eq!(
            steps(&[(20.0, 110.0), (260.0, 500.0)], Side::Right, right()),
            [false]
        );
    }

    #[test]
    fn standing_still_or_going_straight_down_heads_nowhere() {
        let way = [
            (100.0, 110.0),
            (140.0, 130.0),
            (140.0, 130.0),
            (140.0, 131.0),
        ];
        assert_eq!(steps(&way, Side::Right, right()), [true, false, false]);
    }

    #[test]
    fn a_menu_over_or_under_it_is_headed_for_the_same_way() {
        let from = at(150.0, 400.0);
        let over = area(100.0, 100.0, 200.0, 200.0);
        let heads = |to, menu| heads_to(from, from, to, menu);
        assert!(heads(at(150.0, 380.0), over));
        assert!(heads(at(190.0, 340.0), over));
        assert!(!heads(at(190.0, 395.0), over), "along, not up");
        assert!(!heads(at(150.0, 420.0), over));
        let under = area(100.0, 500.0, 200.0, 200.0);
        assert!(heads(at(170.0, 450.0), under));
        assert!(!heads(at(150.0, 380.0), under));
        assert!(heads(at(180.0, 390.0), area(200.0, 300.0, 200.0, 200.0)));
    }

    #[test]
    fn it_goes_right_then_left_and_on_the_same_way_from_there() {
        let menu = area(300.0, 50.0, 200.0, 200.0);
        let side = |width, window, only| side_with_room(menu, px(width), px(window), only);
        assert_eq!(side(200.0, 1000.0, None), Some(Side::Right));
        assert_eq!(side(200.0, 706.0, None), Some(Side::Right), "it just fits");
        assert_eq!(side(200.0, 705.0, None), Some(Side::Left));
        assert_eq!(side(294.0, 705.0, None), Some(Side::Left), "it just fits");
        assert_eq!(side(295.0, 705.0, None), None);
        assert_eq!(side(200.0, 1000.0, Some(Side::Left)), Some(Side::Left));
        assert_eq!(side(200.0, 705.0, Some(Side::Right)), None);
    }

    #[test]
    fn it_touches_its_menu_level_with_the_row_and_stays_in_the_window() {
        let menu = area(100.0, 50.0, 200.0, 300.0);
        let window = size(px(700.0), px(400.0));
        let place =
            |side, row, high| beside(side, menu, px(row), size(px(200.0), px(high)), window);
        let right = place(Side::Right, 120.0, 100.0);
        assert_eq!(right.origin, at(298.0, 115.0));
        assert!(right.left() < menu.right());
        let left = place(Side::Left, 120.0, 100.0);
        assert!(left.right() > menu.left());
        // Low in the window it's moved up; as high as the window, it fills it.
        assert_eq!(place(Side::Right, 330.0, 150.0).bottom(), px(392.0));
        assert_eq!(place(Side::Right, 330.0, 384.0).top(), MARGIN);
    }
}
