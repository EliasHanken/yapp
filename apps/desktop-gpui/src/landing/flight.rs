//! What's on its way, drawn over all else with a soft piece of the field behind it. It keeps its
//! place where it's going, so what's round it is laid out as if it were there.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, SharedString, TextAlign, Window,
    fill, point, px, size,
};

use super::Landing;
use crate::mention_pills::{PillColors, RADIUS, pill_bounds};
use crate::motion::between;

/// How far the piece of the field goes past the words as they land, and how round it is.
const ROOM: Point<Pixels> = point(px(12.0), px(8.0));
const ROUND: Pixels = px(22.0);
/// Over so many points from the edge of the field a name put before the words comes up.
const COMES_UP: f32 = 18.0;

/// `words`, which are on their way as `landing` says, with a piece of the field in `color`. Whom
/// they ask comes up before them in `name`'s colours.
pub(crate) fn aloft(
    words: AnyElement,
    landing: Landing,
    (color, name): (Hsla, PillColors),
    now: Instant,
) -> AnyElement {
    let piece = Rc::new(Cell::default());
    let behind = Behind {
        words,
        lead: landing.lead.clone(),
        name,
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
        self.landing.measure(bounds, window);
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
        let left = list.left().min(field.left());
        let right = list.right().max(field.right());
        let bottom = window.viewport_size().height;
        let mask = ContentMask {
            bounds: Bounds::from_corners(point(left, list.top()), point(right, bottom)),
        };
        // Solid enough to read the words while they're over the field.
        let seen = (flown * 9.0).min(1.0) * ((1.0 - flown) * 2.2).min(1.0);
        // There's no room for the name until they've come a little way to the right.
        let room = f32::from(at.x - field.left()) / COMES_UP;
        let by_then = (flown - 0.7) / 0.3;
        self.piece.set(Piece {
            at: piece,
            words: Bounds::new(at, bounds.size),
            lead_wide: self.landing.shared.get().lead_wide,
            lead: room.max(by_then).clamp(0.0, 1.0),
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
    lead: Option<SharedString>,
    name: PillColors,
    piece: Rc<Cell<Piece>>,
}

/// A piece of the field, as it is now, and the words on it.
#[derive(Clone, Copy, Default)]
struct Piece {
    at: Bounds<Pixels>,
    color: Hsla,
    words: Bounds<Pixels>,
    /// How wide the name before them is, and how much of it is seen.
    lead_wide: Pixels,
    lead: f32,
}

impl Behind {
    /// `name`, as it lies before the words, as much as it's seen.
    fn paint_name(&self, name: &str, piece: Piece, window: &mut Window, cx: &mut App) {
        let style = window.text_style();
        let mut run = style.to_run(name.len());
        run.color = self.name.text.opacity(piece.lead);
        let size = style.font_size.to_pixels(window.rem_size());
        let name = SharedString::from(name.to_owned());
        let line = (window.text_system()).shape_line(name, size, &[run], None);
        let (from, high) = (piece.words.origin, piece.words.size.height);
        let pill = pill_bounds(Bounds::new(from, gpui::size(line.width(), high)));
        let under = fill(pill, self.name.fill.opacity(piece.lead));
        window.paint_quad(under.corner_radii(px(RADIUS)));
        // A name that can't be drawn is there once the words have landed.
        let _ = line.paint(from, high, TextAlign::Left, None, window, cx);
    }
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
        let piece = self.piece.get();
        window.paint_quad(fill(piece.at, piece.color).corner_radii(ROUND));
        let lead = self.lead.as_ref().filter(|_| piece.lead_wide > px(0.0));
        let Some(lead) = lead.filter(|_| piece.lead < 1.0) else {
            return self.words.paint(window, cx);
        };
        // All but the name, which comes up by itself.
        let mut others = window.content_mask().bounds;
        let begin = piece.words.left() + piece.lead_wide;
        others.size.width = others.right() - begin;
        others.origin.x = begin;
        let others = ContentMask { bounds: others };
        window.with_content_mask(Some(others), |window| self.words.paint(window, cx));
        if piece.lead > 0.0 {
            self.paint_name(lead.trim_end(), piece, window, cx);
        }
    }
}
