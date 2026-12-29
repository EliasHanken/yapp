//! A scroll area that follows the keys. GPUI scrolls nothing into view when Tab moves on,
//! so in a window too low for a dialog the keys would go where you can't see. The dialog
//! puts each of its parts in [`in_view`], and what scrolls ([`follow`]) brings the part the
//! keys came into, or one that grew with them in it, into sight.
//!
//! A text input asks for the row its caret is in by itself, whenever that moves. A page that
//! can get lower under what has the keys, as when a save bar comes, keeps it in sight with
//! [`KeptInView`].

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ElementId, FocusHandle, Global, IntoElement, ParentElement as _,
    Pixels, Point, RenderOnce, ScrollHandle, Styled as _, Window, canvas, div, point, prelude::*,
    px,
};

/// How much is seen past the part.
const MARGIN: f32 = 12.0;

/// `part` of what scrolls, called `id` among the parts.
pub(crate) fn in_view(id: impl Into<ElementId>, part: impl IntoElement) -> InView {
    InView {
        id: id.into(),
        part: part.into_any_element(),
        only: None,
    }
}

/// [`in_view`], for one with parts of its own: all of it is brought into view as `keys`,
/// which it tracks, gets the keys itself, and then only what they go on to in it.
pub(crate) fn in_view_with(
    id: impl Into<ElementId>,
    keys: &FocusHandle,
    part: impl IntoElement,
) -> InView {
    InView {
        only: Some(keys.clone()),
        ..in_view(id, part)
    }
}

#[derive(IntoElement)]
pub(crate) struct InView {
    id: ElementId,
    part: AnyElement,
    /// It asks to be seen only while this has the keys, not something else in it.
    only: Option<FocusHandle>,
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
    fn drawn(
        &self,
        only: Option<&FocusHandle>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let now = window.focused(cx);
        if self.seen.replace(now.clone()) != now {
            // Something as new as this draw is known to be in here only in the next.
            window.defer(cx, |window, _| window.refresh());
        }
        let inside = match only {
            Some(only) => only.is_focused(window),
            None => self.keys.contains_focused(window, cx),
        };
        if inside {
            has_keys_at(bounds, window, cx);
        }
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
        let (keys, only) = (part.read(cx).keys.clone(), self.only);
        div().relative().track_focus(&keys).child(self.part).child(
            canvas(
                move |bounds, window, cx| {
                    part.update(cx, |part, cx| part.drawn(only.as_ref(), bounds, window, cx));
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
            bring_into_view(part, scroll.bounds(), &scroll, window, cx);
        }
    }
}

/// [`follow`], for a row that scrolls sideways.
pub(crate) fn follow_sideways(
    scroll: &ScrollHandle,
) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
    let scroll = scroll.clone();
    move |_, window, cx| {
        let Some(part) = window.take_autoscroll() else {
            return;
        };
        let area = scroll.bounds();
        let (seen, part) = (area.left()..area.right(), part.left()..part.right());
        if let Some(by) = into_view(part, seen) {
            let offset = scroll.offset();
            scroll_to(point(offset.x + by, offset.y), &scroll, window, cx);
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
            bring_into_view(part, scroll.bounds(), &scroll, window, cx);
        } else {
            window.request_autoscroll(part);
        }
    }
}

/// Where what has the keys is, as it's drawn: its part or the row its caret is in.
struct Place {
    keys: FocusHandle,
    at: Bounds<Pixels>,
}

impl Global for Place {}

/// What has the keys in `window` is drawn `at`.
pub(crate) fn has_keys_at(at: Bounds<Pixels>, window: &Window, cx: &mut App) {
    if let Some(keys) = window.focused(cx) {
        cx.set_global(Place { keys, at });
    }
}

#[cfg(test)]
pub(crate) fn place_with_keys(cx: &App) -> Option<Bounds<Pixels>> {
    cx.try_global::<Place>().map(|place| place.at)
}

/// The same, if it's what has the keys now that said where it is.
#[cfg(test)]
pub(crate) fn place_of_focused(window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    let place = cx.try_global::<Place>();
    let place = place.filter(|place| place.keys.is_focused(window));
    place.map(|place| place.at)
}

/// What a page keeps of its last draw.
#[derive(Clone, Default)]
pub(crate) struct KeptInView(Rc<RefCell<Drawn>>);

#[derive(Default)]
struct Drawn {
    offset: Point<Pixels>,
    /// What had the keys, if all of it was in sight.
    in_sight: Option<FocusHandle>,
}

impl KeptInView {
    /// [`follow`], for a page that can get lower or grow above what has the keys: as long
    /// as that was in sight it stays so. Scrolled away from, it's left there until the keys
    /// move or you write on. What's under the top `over` of it isn't in sight.
    pub(crate) fn follow(
        &self,
        scroll: &ScrollHandle,
        over: Pixels,
    ) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let (KeptInView(last), scroll) = (self.clone(), scroll.clone());
        move |_, window, cx| {
            let mut area = scroll.bounds();
            area.origin.y += over;
            area.size.height -= over;
            // One beside the page, such as the field over the list, isn't the page's.
            let on_page =
                |at: &Bounds<Pixels>| at.left() >= area.left() && at.left() < area.right();
            let asked = match window.take_autoscroll() {
                Some(at) if !on_page(&at) => {
                    window.request_autoscroll(at);
                    None
                }
                asked => asked,
            };
            let place = (cx.try_global::<Place>())
                .filter(|place| place.keys.is_focused(window) && on_page(&place.at))
                .map(|place| (place.keys.clone(), place.at));
            let seen = |at: Bounds<Pixels>| at.top() >= area.top() && at.bottom() <= area.bottom();
            let mut last = last.borrow_mut();
            let before = scroll.offset();
            // Out of sight now without being scrolled: something came over or above it.
            let kept = place.as_ref().filter(|(keys, at)| {
                last.offset == before && last.in_sight.as_ref() == Some(keys) && !seen(*at)
            });
            if let Some(at) = asked.or(kept.map(|(_, at)| *at)) {
                bring_into_view(at, area, &scroll, window, cx);
            }
            last.offset = scroll.offset();
            let moved = last.offset - before;
            last.in_sight = place
                .filter(|(_, at)| seen(*at + moved))
                .map(|(keys, _)| keys);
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

/// Scroll `part` into `area`, which is what's seen of what scrolls.
fn bring_into_view(
    part: Bounds<Pixels>,
    area: Bounds<Pixels>,
    scroll: &ScrollHandle,
    window: &Window,
    cx: &mut App,
) {
    let (seen, part) = (area.top()..area.bottom(), part.top()..part.bottom());
    if let Some(by) = into_view(part, seen) {
        let offset = scroll.offset();
        scroll_to(point(offset.x, offset.y + by), scroll, window, cx);
    }
}

/// Scroll to `offset`, or as far as there is, and draw again if that moves anything. The last
/// part may have less under it than the room it's given: whoever asks for it at every draw would
/// have the window draw for ever.
fn scroll_to(offset: Point<Pixels>, scroll: &ScrollHandle, window: &Window, cx: &mut App) {
    let (now, most) = (scroll.offset(), scroll.max_offset());
    let to = offset.max(&-most).min(&Point::default());
    if to != now {
        scroll.set_offset(to);
        window.defer(cx, |window, _| window.refresh());
    }
}

/// How far to move `part` so that it's `seen` with some room round it, its start first if
/// it's longer than that; `None` if it is.
fn into_view(part: Range<Pixels>, seen: Range<Pixels>) -> Option<Pixels> {
    let margin = px(MARGIN);
    let before = seen.start + margin - part.start;
    let past = part.end + margin - seen.end;
    if before > px(0.0) {
        Some(before)
    } else if past > px(0.0) {
        Some(-past.min(-before))
    } else {
        None
    }
}
