//! What's on its way, drawn over all else with a soft piece of the field behind it. It keeps its
//! place where it's going, so what's round it is laid out as if it were there.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, Window, fill, point, px, size,
};

use super::Landing;
use crate::motion::between;

/// How far the piece of the field goes past the words as they land, and how round it is.
const ROOM: Point<Pixels> = point(px(12.0), px(8.0));
const ROUND: Pixels = px(22.0);

/// `words`, which are on their way as `landing` says, with a piece of the field in `color`.
pub(crate) fn aloft(words: AnyElement, landing: Landing, color: Hsla, now: Instant) -> AnyElement {
    let piece = Rc::new(Cell::default());
    let behind = Behind {
        words,
        piece: piece.clone(),
    };
    let flight = Flight {
        words: Some(behind.into_any_element()),
        piece,
        landing,
        color,
        now,
    };
    flight.into_any_element()
}

struct Flight {
    words: Option<AnyElement>,
    piece: Rc<Cell<Piece>>,
    landing: Landing,
    color: Hsla,
    now: Instant,
}

impl Element for Flight {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
        let words = self.words.as_mut().expect("laid out once");
        (words.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let Some(words) = self.words.take() else {
            return;
        };
        self.landing.measure(window);
        self.landing.sets_out(self.now);
        let at = self.landing.at(bounds, self.now);
        let flown = self.landing.flown(self.now).clamp(0.0, 1.0);
        // The whole field at first, and then closer and closer round the words.
        let field = self.landing.field;
        let moved = at - self.landing.start(bounds.size);
        let left_behind = Bounds::new(field.origin + moved, field.size);
        let words_wide = self.landing.shared.get().words_wide;
        let wide = words_wide.map_or(bounds.size.width, |wide| wide.min(bounds.size.width));
        let close = size(wide, bounds.size.height) + size(ROOM.x * 2.0, ROOM.y * 2.0);
        let close = Bounds::new(at - ROOM, close);
        let piece = mix(left_behind, close, flown);
        let list = window.content_mask().bounds;
        // Never over what's above the list, nor past the sides of where it comes from and goes.
        // A name put before the words comes out from under the edge of the field.
        let left = match self.landing.shared.get().lead_wide > px(0.0) {
            true => piece.left().max(px(0.0)),
            false => list.left().min(field.left()),
        };
        let right = list.right().max(field.right());
        let bottom = window.viewport_size().height;
        let mask = ContentMask {
            bounds: Bounds::from_corners(point(left, list.top()), point(right, bottom)),
        };
        // Solid enough to read the words while they're over the field.
        let seen = (flown * 9.0).min(1.0) * ((1.0 - flown) * 2.2).min(1.0);
        self.piece.set(Piece {
            at: piece,
            color: self.color.opacity(seen),
        });
        let offset = window.element_offset() + (at - bounds.origin);
        window.defer_draw(words, offset, 0, Some(mask));
        window.request_animation_frame();
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

fn mix(a: Bounds<Pixels>, b: Bounds<Pixels>, share: f32) -> Bounds<Pixels> {
    let part = |a: Pixels, b: Pixels| px(between(a.into(), b.into(), share));
    Bounds::from_corners(
        point(part(a.left(), b.left()), part(a.top(), b.top())),
        point(part(a.right(), b.right()), part(a.bottom(), b.bottom())),
    )
}

/// The words, and the piece of the field behind them.
struct Behind {
    words: AnyElement,
    piece: Rc<Cell<Piece>>,
}

/// A piece of the field, as it is now.
#[derive(Clone, Copy, Default)]
struct Piece {
    at: Bounds<Pixels>,
    color: Hsla,
}

impl Element for Behind {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
        (self.words.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.words.prepaint(window, cx);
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
        let Piece { at, color } = self.piece.get();
        window.paint_quad(fill(at, color).corner_radii(ROUND));
        self.words.paint(window, cx);
    }
}
