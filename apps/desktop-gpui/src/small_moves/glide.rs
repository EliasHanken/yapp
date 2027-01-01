//! A row that changed places glides from its old one to its new, so you see who passed whom;
//! so does a tile on a call's stage, which moves both ways. Its place is the new one at once,
//! for the keys and for what's measured: only what's drawn, and what the pointer finds, is on
//! its way.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Size, Styled as _, Window, canvas, point, px,
};

use crate::motion::{Moving, trip};

/// In its place.
const STILL: Point<Pixels> = point(px(0.0), px(0.0));

/// A list whose rows glide, made anew for each draw.
#[derive(Clone, Default)]
pub(crate) struct Gliding {
    /// Where the list begins, so that it moving as a whole isn't a move of its rows.
    origin: Rc<Cell<Point<Pixels>>>,
    wide: Rc<Cell<Pixels>>,
}

impl Gliding {
    /// The list's first child, which finds out where that is. The list must be `relative`.
    pub(crate) fn top_mark(&self) -> impl IntoElement + use<> {
        let (origin, wide) = (self.origin.clone(), self.wide.clone());
        let tell = move |list: Bounds<Pixels>, _: &mut Window, _: &mut App| {
            origin.set(list.origin);
            wide.set(list.size.width);
        };
        canvas(tell, |_, _, _, _| {}).absolute().inset_0()
    }

    /// `row`, the `nth` of the list, known by `id` wherever it is.
    pub(crate) fn row(&self, id: ElementId, nth: usize, row: impl IntoElement) -> Glide {
        Glide {
            id,
            nth,
            list: self.origin.clone(),
            pushed: None,
            row: row.into_any_element(),
        }
    }

    /// The same for one that also glides, and doesn't jump, when its neighbours push it: one
    /// before it grew, or got smaller. A list that changes its width takes it along at once.
    pub(crate) fn pushed(&self, id: ElementId, nth: usize, row: impl IntoElement) -> Glide {
        Glide {
            pushed: Some(self.wide.clone()),
            ..self.row(id, nth, row)
        }
    }
}

pub(crate) struct Glide {
    id: ElementId,
    nth: usize,
    list: Rc<Cell<Point<Pixels>>>,
    /// How wide the list is, where its neighbours push it.
    pushed: Option<Rc<Cell<Pixels>>>,
    row: AnyElement,
}

/// Where a row was drawn last. Gone with it: a row that comes back stands still.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    nth: usize,
    /// How wide its list is, if it glides when it's pushed.
    within: Option<Pixels>,
    /// From where its list begins.
    at: Point<Pixels>,
    /// How far from there it's still drawn, across and down.
    off: [Moving; 2],
}

impl Place {
    /// How far from its place it's drawn at `now`.
    fn away(&self, now: Instant) -> Point<Pixels> {
        let [x, y] = self.off.map(|off| px(off.at(now)));
        point(x, y)
    }

    /// It's the `nth` now, at `at`. Coming from further than `most` either way it begins
    /// there.
    fn next(
        was: Option<Place>,
        nth: usize,
        within: Option<Pixels>,
        at: Point<Pixels>,
        now: Instant,
        most: Size<Pixels>,
    ) -> Place {
        let Some(was) = was else {
            let off = [Moving::points(0.0, now); 2];
            return Place {
                nth,
                within,
                at,
                off,
            };
        };
        let pushed = within.is_some() && within == was.within && at != was.at;
        if was.nth == nth && !pushed {
            return Place { within, at, ..was };
        }
        let (moved, mut off) = (was.at - at, was.off);
        let ways = [(moved.x, most.width), (moved.y, most.height)];
        for (off, (moved, most)) in off.iter_mut().zip(ways) {
            off.shift(f32::from(moved));
            let (begins, most) = (off.at(now), f32::from(most));
            if begins.abs() > most {
                off.stand(begins.clamp(-most, most), now);
            }
        }
        let by = trip(off[0].at(now).hypot(off[1].at(now)));
        off.iter_mut().for_each(|off| off.go(0.0, by, now));
        Place {
            nth,
            within,
            at,
            off,
        }
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.row.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        at: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let (at, now) = (at.origin - self.list.get(), cx.background_executor().now());
        // No further than what's in view: the rest wouldn't be seen, only be fast.
        let most = match cx.reduce_motion() {
            true => Size::default(),
            false => window.content_mask().bounds.size,
        };
        let within = self.pushed.as_ref().map(|wide| wide.get());
        let away = id.map_or(STILL, |id| {
            window.with_element_state(id, |was, _| {
                let place = Place::next(was, self.nth, within, at, now, most);
                (place.away(now), place)
            })
        });
        if away != STILL {
            window.request_animation_frame();
        }
        window.with_element_offset(away, |window| {
            self.row.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.row.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::size;

    use super::*;

    const MOST: Size<Pixels> = size(px(400.0), px(300.0));

    fn down(y: f32) -> Point<Pixels> {
        point(px(0.0), px(y))
    }

    #[test]
    fn it_leaves_from_where_it_was_seen_and_ends_in_its_place() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let first = Place::next(None, 4, None, down(160.0), t, MOST);
        assert_eq!(first.away(t), STILL, "what's new stands still");
        let moved = Place::next(Some(first), 0, None, down(0.0), at(10), MOST);
        assert_eq!(moved.away(at(10)), down(160.0));
        assert_eq!(moved.away(at(900)), STILL);
        // Turned round on its way, it goes on from there.
        let seen = moved.away(at(50));
        assert!(px(0.0) < seen.y && seen.y < px(160.0));
        let back = Place::next(Some(moved), 4, None, down(160.0), at(50), MOST);
        assert_eq!(back.away(at(50)), seen - down(160.0));
    }

    #[test]
    fn a_long_way_begins_at_the_edge_and_the_same_place_is_no_move() {
        let t = Instant::now();
        let first = Place::next(None, 49, None, down(2000.0), t, MOST);
        let moved = Place::next(Some(first), 0, None, down(0.0), t, MOST);
        assert_eq!(moved.away(t), down(300.0));
        let pushed = Place::next(Some(first), 49, None, down(2400.0), t, MOST);
        assert_eq!(pushed.away(t), STILL, "the rows above it only grew");
        let still = Place::next(Some(first), 0, None, down(0.0), t, Size::default());
        assert_eq!(still.away(t), STILL, "less motion");
    }

    #[test]
    fn what_its_neighbours_push_glides_unless_the_list_is_resized() {
        let (t, wide) = (Instant::now(), Some(px(400.0)));
        let first = Place::next(None, 2, wide, down(40.0), t, MOST);
        let pushed = Place::next(Some(first), 2, wide, down(70.0), t, MOST);
        assert_eq!(pushed.away(t), down(-30.0));
        assert_eq!(pushed.away(t + Duration::from_millis(900)), STILL);
        let resized = Place::next(Some(first), 2, Some(px(300.0)), down(70.0), t, MOST);
        assert_eq!(resized.away(t), STILL);
    }

    #[test]
    fn a_tile_glides_both_ways_at_once() {
        let t = Instant::now();
        // The first of a row, which was the last of the row above.
        let last_above = point(px(620.0), px(0.0));
        let first = Place::next(None, 3, None, last_above, t, MOST);
        let moved = Place::next(Some(first), 2, None, point(px(310.0), px(185.0)), t, MOST);
        assert_eq!(moved.away(t), point(px(310.0), px(-185.0)));
        let later = t + Duration::from_millis(900);
        assert_eq!(moved.away(later), STILL);
        // A window that changed its size moves every tile, and none of them glides.
        let resized = Place::next(Some(first), 3, None, point(px(400.0), px(0.0)), t, MOST);
        assert_eq!(resized.away(t), STILL);
    }
}
