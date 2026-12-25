//! A row that changed places glides from its old one to its new, so you see who passed whom.
//! Its place is the new one at once, for the keys and for what's measured: only what's drawn,
//! and what the pointer finds, is on its way.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Styled as _, Window, canvas, ease_out_quint, point, px,
};

const GLIDE: Duration = Duration::from_millis(180);

/// A list whose rows glide, made anew for each draw.
#[derive(Clone, Default)]
pub(crate) struct Gliding {
    /// Where the list begins, so that it moving as a whole isn't a move of its rows.
    top: Rc<Cell<Pixels>>,
}

impl Gliding {
    /// The list's first child, which finds out where that is. The list must be `relative`.
    pub(crate) fn top_mark(&self) -> impl IntoElement + use<> {
        let top = self.top.clone();
        canvas(move |list, _, _| top.set(list.top()), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// `row`, the `nth` of the list, known by `id` wherever it is.
    pub(crate) fn row(&self, id: ElementId, nth: usize, row: impl IntoElement) -> Glide {
        Glide {
            id,
            nth,
            list: self.top.clone(),
            row: row.into_any_element(),
        }
    }
}

pub(crate) struct Glide {
    id: ElementId,
    nth: usize,
    list: Rc<Cell<Pixels>>,
    row: AnyElement,
}

/// Where a row was drawn last. Gone with it: a row that comes back stands still.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    nth: usize,
    /// From the top of its list.
    y: Pixels,
    /// How far away it came from, and when.
    from: Pixels,
    since: Instant,
}

impl Place {
    /// How far from its place it's drawn at `now`.
    fn away(&self, now: Instant) -> Pixels {
        let gone = now.saturating_duration_since(self.since);
        let share = (gone.as_secs_f32() / GLIDE.as_secs_f32()).min(1.0);
        self.from * (1.0 - ease_out_quint()(share))
    }

    /// It's the `nth` now, at `y`. Coming from further than `most` it begins there.
    fn next(was: Option<Place>, nth: usize, y: Pixels, now: Instant, most: Pixels) -> Place {
        let still = Place {
            nth,
            y,
            from: px(0.0),
            since: now,
        };
        match was {
            None => still,
            Some(was) if was.nth == nth => Place { y, ..was },
            Some(was) => Place {
                from: (was.y + was.away(now) - y).clamp(-most, most),
                ..still
            },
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
        let (y, now) = (at.top() - self.list.get(), cx.background_executor().now());
        // No further than what's in view: the rest wouldn't be seen, only be fast.
        let most = match cx.reduce_motion() {
            true => px(0.0),
            false => window.content_mask().bounds.size.height,
        };
        let away = id.map_or(px(0.0), |id| {
            window.with_element_state(id, |was, _| {
                let place = Place::next(was, self.nth, y, now, most);
                (place.away(now), place)
            })
        });
        if away != px(0.0) {
            window.request_animation_frame();
        }
        window.with_element_offset(point(px(0.0), away), |window| {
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
    use super::*;

    const MOST: Pixels = px(300.0);

    #[test]
    fn it_leaves_from_where_it_was_seen_and_ends_in_its_place() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let first = Place::next(None, 4, px(160.0), t, MOST);
        assert_eq!(first.away(t), px(0.0), "what's new stands still");
        let moved = Place::next(Some(first), 0, px(0.0), at(10), MOST);
        assert_eq!(moved.away(at(10)), px(160.0));
        assert_eq!(moved.away(at(500)), px(0.0));
        // Turned round on its way, it goes on from there.
        let seen = moved.away(at(50));
        assert!(px(0.0) < seen && seen < px(160.0));
        let back = Place::next(Some(moved), 4, px(160.0), at(50), MOST);
        assert_eq!(back.away(at(50)), seen - px(160.0));
    }

    #[test]
    fn a_long_way_begins_at_the_edge_and_the_same_place_is_no_move() {
        let t = Instant::now();
        let first = Place::next(None, 49, px(2000.0), t, MOST);
        let moved = Place::next(Some(first), 0, px(0.0), t, MOST);
        assert_eq!(moved.away(t), MOST);
        let pushed = Place::next(Some(first), 49, px(2400.0), t, MOST);
        assert_eq!(pushed.away(t), px(0.0), "the rows above it only grew");
        let still = Place::next(Some(first), 0, px(0.0), t, px(0.0));
        assert_eq!(still.away(t), px(0.0), "less motion");
    }
}
