//! A scroll area that follows the keys. GPUI scrolls nothing into view when Tab moves on,
//! so in a window too low for a dialog the keys would go where you can't see. The dialog
//! puts each of its parts in [`in_view`], and what scrolls ([`follow`]) brings the part the
//! keys came into, or one that grew with them in it, into sight.

use std::cell::RefCell;

use gpui::{
    AnyElement, App, Bounds, ElementId, FocusHandle, IntoElement, ParentElement as _, Pixels,
    RenderOnce, ScrollHandle, Styled as _, Window, canvas, div, prelude::*, px,
};

/// How much is seen past the part.
const MARGIN: f32 = 12.0;

/// `part` of what scrolls, called `id` among the parts.
pub(crate) fn in_view(id: impl Into<ElementId>, part: impl IntoElement) -> InView {
    InView {
        id: id.into(),
        part: part.into_any_element(),
    }
}

#[derive(IntoElement)]
pub(crate) struct InView {
    id: ElementId,
    part: AnyElement,
}

/// What a part keeps between draws.
struct Part {
    keys: FocusHandle,
    /// What had the keys when it was last drawn.
    seen: RefCell<Option<FocusHandle>>,
    /// With what in it, and how high, it was last brought into view.
    shown: RefCell<Option<(FocusHandle, Pixels)>>,
}

impl Part {
    /// Drawn at `bounds`.
    fn drawn(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let now = window.focused(cx);
        if self.seen.replace(now.clone()) != now {
            // Something as new as this draw is known to be in here only in the next.
            window.defer(cx, |window, _| window.refresh());
        }
        let inside = self.keys.contains_focused(window, cx);
        let shows = now.filter(|_| inside).map(|f| (f, bounds.size.height));
        if shows.is_some() && *self.shown.borrow() != shows {
            window.request_autoscroll(bounds);
        }
        self.shown.replace(shows);
    }
}

impl RenderOnce for InView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let part = window.use_keyed_state(self.id, cx, |_, cx| Part {
            keys: cx.focus_handle(),
            seen: RefCell::default(),
            shown: RefCell::default(),
        });
        let keys = part.read(cx).keys.clone();
        div().relative().track_focus(&keys).child(self.part).child(
            canvas(
                move |bounds, window, cx| {
                    part.update(cx, |part, cx| part.drawn(bounds, window, cx));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

/// For `on_children_prepainted` of what scrolls by `scroll`: bring the part that asked into
/// view, its top first if it's higher than that.
pub(crate) fn follow(
    scroll: &ScrollHandle,
) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
    let scroll = scroll.clone();
    move |_, window, cx| {
        if let Some(part) = window.take_autoscroll() {
            bring_into_view(part, &scroll, window, cx);
        }
    }
}

/// [`follow`], for what scrolls inside something that does too, with its parts as its
/// children: a part drawn before it, a dialog's header, is left to what's around both.
pub(crate) fn follow_within(
    scroll: &ScrollHandle,
) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
    let scroll = scroll.clone();
    move |_, window, cx| {
        let Some(part) = window.take_autoscroll() else {
            return;
        };
        if is_one_of(&scroll, part) {
            bring_into_view(part, &scroll, window, cx);
        } else {
            window.request_autoscroll(part);
        }
    }
}

/// Whether `part` is a child of what scrolls by `scroll`. The handle knows them as they are
/// before they're scrolled, and a draw may round either to a whole pixel.
fn is_one_of(scroll: &ScrollHandle, part: Bounds<Pixels>) -> bool {
    let near = |a: Pixels, b: Pixels| (a - b).abs() <= px(1.0);
    let offset = scroll.offset();
    (0..scroll.children_count())
        .filter_map(|at| scroll.bounds_for_item(at))
        .any(|child| {
            near(child.top() + offset.y, part.top())
                && near(child.bottom() + offset.y, part.bottom())
        })
}

fn bring_into_view(part: Bounds<Pixels>, scroll: &ScrollHandle, window: &Window, cx: &mut App) {
    let (area, margin, mut offset) = (scroll.bounds(), px(MARGIN), scroll.offset());
    let (over, under) = (
        area.top() + margin - part.top(),
        part.bottom() + margin - area.bottom(),
    );
    if over > px(0.0) {
        offset.y += over;
    } else if under > px(0.0) {
        offset.y -= under.min(-over);
    } else {
        return;
    }
    scroll.set_offset(offset);
    window.defer(cx, |window, _| window.refresh());
}
