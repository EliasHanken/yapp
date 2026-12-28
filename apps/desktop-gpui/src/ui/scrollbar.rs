//! The scrollbar of everything that scrolls up and down: how much there is, and where you are in
//! it. Three calls, each the last on what scrolls:
//!
//! - [`Scrolls::scrolls`]: an area that scrolls, with a bar of its own.
//! - [`Scrolls::scrolls_with`]: the same, with the view's handle.
//! - [`HasScrollbar::scrollbar`]: a `list` or `uniform_list`, which scroll by themselves.
//!
//! The bar lies over the right edge and takes no room, so nothing moves as it comes or goes. It
//! is there, faintly, as long as there's more than fits, and clearer under the pointer. What
//! stands at that edge keeps [`LANE`] free. It's for the pointer alone: Tab passes it by and a
//! screen reader hears nothing of it, as the keys scroll without it. It never moves by itself, so
//! it's the same with less motion.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Element, ElementId, EntityId,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, InteractiveElement as _,
    IntoElement, LayoutId, List, ListState, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, ScrollHandle, Stateful, StatefulInteractiveElement as _, UniformList,
    Window, fill, point, px, size,
};

mod extent;
mod moves;
mod notch;
#[cfg(test)]
mod tests;

use crate::theme::Theme;
use extent::{Extent, Handle};
use moves::Average;
pub(crate) use moves::Moves;

/// The strip at the right edge that's the bar's: a button or words there would be under it.
pub(crate) const LANE: f32 = 10.0;
/// Between the handle and the top and bottom.
const INSET: f32 = 2.0;
/// How far from its place the handle is before it's said to be elsewhere.
const APART: f32 = 4.0;

/// How wide the bar is.
#[derive(Clone, Copy)]
struct Wide {
    lane: f32,
    /// The handle, at rest and under the pointer, and how far it is from the edge.
    rest: f32,
    over: f32,
    inset: f32,
}

const USUAL: Wide = Wide {
    lane: LANE,
    rest: 4.0,
    over: 8.0,
    inset: 2.0,
};
/// Beside something that comes nearly to the edge.
const SLIM: Wide = Wide {
    lane: 5.0,
    rest: 3.0,
    over: 4.0,
    inset: 1.0,
};
/// How often a drag looks again at where it got to: rows drawn for the first time may be higher
/// than guessed.
const LOOKS: u8 = 4;

type OnMoved = Rc<dyn Fn(&mut App)>;

/// An area that scrolls up and down, with its bar.
pub(crate) trait Scrolls {
    /// It keeps its own place.
    fn scrolls(self, t: &Theme) -> Scrolled;
    /// Its place is in `scroll`.
    fn scrolls_with(self, scroll: &ScrollHandle, t: &Theme) -> Scrolled;
}

impl Scrolls for Stateful<gpui::Div> {
    fn scrolls(mut self, t: &Theme) -> Scrolled {
        let id = id_of(self.interactivity().element_id.as_ref());
        let area = self.overflow_y_scroll();
        Scrolled::new(id, What::Own(Some(Box::new(area))), t)
    }

    fn scrolls_with(mut self, scroll: &ScrollHandle, t: &Theme) -> Scrolled {
        let id = id_of(self.interactivity().element_id.as_ref());
        let area = self.overflow_y_scroll().track_scroll(scroll);
        Scrolled::new(id, What::Given(area.into_any_element(), scroll.into()), t)
    }
}

/// A list that scrolls by itself, with its bar.
pub(crate) trait HasScrollbar: IntoElement + Sized {
    /// `moves` is what the list keeps its place in; `id` is the bar's own.
    fn scrollbar(self, id: impl Into<ElementId>, moves: impl Into<Moves>, t: &Theme) -> Scrolled {
        let what = What::Given(self.into_any_element(), moves.into());
        Scrolled::new(id.into(), what, t)
    }
}

impl HasScrollbar for List {}
impl HasScrollbar for UniformList {}

/// A list whose first `unloaded` rows aren't here yet, though it's known about how many they are.
/// The bar counts them, so it stays where it is as they come.
pub(crate) fn with_unloaded(rows: &ListState, unloaded: f32) -> Moves {
    Moves::Rows(rows.clone(), unloaded)
}

fn id_of(area: Option<&ElementId>) -> ElementId {
    let area = area.cloned().unwrap_or_else(|| "scrolls".into());
    ElementId::from((area, "scrollbar"))
}

enum What {
    /// An area that has no handle yet.
    Own(Option<Box<Stateful<gpui::Div>>>),
    Given(AnyElement, Moves),
}

/// Something that scrolls, laid out as it is by itself, and its bar over it.
pub(crate) struct Scrolled {
    id: ElementId,
    what: What,
    colors: [gpui::Hsla; 3],
    wide: Wide,
    on_moved: Option<OnMoved>,
}

/// What the bar keeps between frames.
#[derive(Clone, Default)]
struct Kept(Rc<Bar>);

#[derive(Default)]
struct Bar {
    scroll: ScrollHandle,
    average: Cell<Average>,
    is_over: Cell<bool>,
    held: RefCell<Option<Held>>,
}

/// The handle while it's dragged.
#[derive(Clone, Copy)]
struct Held {
    /// Where on it the pointer took it.
    grip: Pixels,
    /// Its length then, which stays until it's let go.
    length: f32,
    /// Where the pointer wants it: as [`Extent::at`].
    to: f32,
    /// What of that stands for where what scrolls is in this frame.
    from: f32,
    /// The pointer is above what's loaded, so as more comes it goes on there.
    waits: bool,
    /// Rows came that nobody had counted. What's read stays, and the handle stays under the
    /// pointer, though it would be elsewhere by itself: it goes there once it's let go.
    apart: bool,
    /// How many rows there were, and how often it has looked, since it was last moved.
    rows: usize,
    looks: u8,
}

/// The bar in this frame.
pub(crate) struct Drawn {
    bar: Kept,
    moves: Moves,
    now: Extent,
    handle: Handle,
    lane: Hitbox,
}

impl Scrolled {
    fn new(id: ElementId, what: What, t: &Theme) -> Scrolled {
        let c = t.colors;
        Scrolled {
            id,
            what,
            colors: [c.faint.opacity(0.5), c.faint, c.muted],
            wide: USUAL,
            on_moved: None,
        }
    }

    /// Half as wide, where what scrolls has no room at that edge.
    pub(crate) fn slim(mut self) -> Scrolled {
        self.wide = SLIM;
        self
    }

    /// The view hears of it when the bar moved it, for what a wheel does by the list's own
    /// handler.
    pub(crate) fn on_moved<T: 'static>(
        mut self,
        cx: &Context<T>,
        heard: impl Fn(&mut T, &mut Context<T>) + 'static,
    ) -> Scrolled {
        let view = cx.weak_entity();
        self.on_moved = Some(Rc::new(move |cx| {
            let _ = view.update(cx, |view, cx| heard(view, cx));
        }));
        self
    }

    fn kept(&self, window: &mut Window) -> Kept {
        window.with_global_id(self.id.clone(), |id, window| {
            window.with_element_state(id, |kept: Option<Kept>, _| {
                let kept = kept.unwrap_or_default();
                (kept.clone(), kept)
            })
        })
    }

    /// The bar over what's drawn at `bounds`, if there's more than fits.
    fn draw(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> Option<Drawn> {
        let bar = self.kept(window);
        let What::Given(_, moves) = &self.what else {
            return None;
        };
        let mut average = bar.0.average.get();
        let now = moves.extent(&mut average);
        bar.0.average.set(average);
        let Some(now) = now else {
            bar.0.held.take();
            bar.0.is_over.set(false);
            return None;
        };
        let track = f32::from(bounds.size.height) - 2.0 * INSET;
        let mut handle = now.handle(track);
        let held = *bar.0.held.borrow();
        if let Some(held) = held {
            handle.length = held.length.min(track);
            let room = track - handle.length;
            // It can't go where the pointer is before that's loaded.
            let waits = held.to < now.at() && moves.waits_for_more(&now);
            let at = if waits { now.at() } else { held.to };
            handle.top = room * at;
            self.look_again(&bar, moves, &now, room, window, cx);
            if let Some(held) = bar.0.held.borrow_mut().as_mut() {
                (held.from, held.waits) = (at, waits);
            }
        }
        let lane = Bounds::new(
            point(bounds.right() - px(self.wide.lane), bounds.top()),
            size(px(self.wide.lane), bounds.size.height),
        );
        let lane = window.insert_hitbox(lane, HitboxBehavior::BlockMouseExceptScroll);
        if held.is_some() {
            window.capture_pointer(lane.id);
        }
        Some(Drawn {
            bar,
            moves: moves.clone(),
            now,
            handle,
            lane,
        })
    }

    /// While the handle is held: rows came, or turned out higher than guessed, so what's seen
    /// isn't yet what's under the pointer.
    fn look_again(
        &self,
        bar: &Kept,
        moves: &Moves,
        now: &Extent,
        room: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut held = bar.0.held.borrow_mut();
        let Some(held) = held.as_mut() else { return };
        let off = (now.at() - held.to).abs() * room;
        if held.rows != moves.count() {
            held.rows = moves.count();
            held.looks = 0;
            held.apart |= !held.waits && off > APART;
        }
        if off < 1.0 || held.apart || held.looks >= LOOKS {
            return;
        }
        held.looks += 1;
        let (to, moves, now) = (held.to, moves.clone(), *now);
        let (moved, view) = (self.on_moved.clone(), window.current_view());
        // The view is being drawn: it hears of it after that.
        window.defer(cx, move |_, cx| {
            moves.go_to(now.moved(now.at(), to), &now);
            if let Some(moved) = moved {
                moved(cx);
            }
            cx.notify(view);
        });
    }
}

impl Element for Scrolled {
    type RequestLayoutState = ();
    type PrepaintState = (Hitbox, Option<Drawn>);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    /// As what scrolls is laid out by itself: the bar is no part of the layout.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let bar = self.kept(window);
        if let What::Own(area) = &mut self.what
            && let Some(area) = area.take()
        {
            let scroll = &bar.0.scroll;
            let area = area.track_scroll(scroll).into_any_element();
            self.what = What::Given(area, scroll.into());
        }
        let What::Given(area, moves) = &mut self.what else {
            return (window.request_layout(gpui::Style::default(), [], cx), ());
        };
        moves.guess_heights(bar.0.average.get());
        (area.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> (Hitbox, Option<Drawn>) {
        // Under all that's in it, where the wheel is heard over any of that.
        let over = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        if let What::Given(area, _) = &mut self.what {
            area.prepaint(window, cx);
        }
        (over, self.draw(bounds, window, cx))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        (over, drawn): &mut (Hitbox, Option<Drawn>),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let What::Given(area, moves) = &mut self.what {
            notch::with_longer_lines(moves, over, window, |window| area.paint(window, cx));
        }
        let Some(drawn) = drawn.take() else {
            #[cfg(test)]
            tests::gone(&self.id, cx);
            return;
        };
        let is_held = drawn.bar.0.held.borrow().is_some();
        let is_over = is_held || drawn.lane.is_hovered(window);
        drawn.bar.0.is_over.set(is_over);
        let [rest, over, held] = self.colors;
        let (width, color) = match (is_held, is_over) {
            (true, _) => (self.wide.over, held),
            (_, true) => (self.wide.over, over),
            _ => (self.wide.rest, rest),
        };
        let handle = Bounds::new(
            point(
                bounds.right() - px(self.wide.inset + width),
                bounds.top() + px(INSET + drawn.handle.top),
            ),
            size(px(width), px(drawn.handle.length)),
        );
        #[cfg(test)]
        tests::seen(&self.id, handle, cx);
        window.paint_quad(fill(handle, color).corner_radii(px(width / 2.0)));
        window.set_cursor_style(CursorStyle::Arrow, &drawn.lane);
        drawn.hears_the_pointer(bounds, self.on_moved.clone(), window);
    }
}

impl Drawn {
    fn hears_the_pointer(
        self,
        bounds: Bounds<Pixels>,
        moved: Option<OnMoved>,
        window: &mut Window,
    ) {
        let view = window.current_view();
        let this = Rc::new(self);
        let top = bounds.top() + px(INSET);
        let track = f32::from(bounds.size.height) - 2.0 * INSET;
        let tell = move |cx: &mut App| {
            if let Some(moved) = &moved {
                moved(cx);
            }
            cx.notify(view);
        };
        let tell = Rc::new(tell);

        let (bar, told) = (this.clone(), tell.clone());
        // In the bubble phase, before what's under it, and after menus that close at any press.
        window.on_mouse_event(move |press: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !bar.lane.is_hovered(window) {
                return;
            }
            cx.stop_propagation();
            // The keys stay where they are.
            window.prevent_default();
            if press.button != MouseButton::Left {
                return;
            }
            let on_track = f32::from(press.position.y - top);
            let Handle { top, length } = bar.handle;
            if on_track < top || on_track > top + length {
                bar.moves.page(on_track > top, bounds.size.height);
                return told(cx);
            }
            bar.bar.0.held.replace(Some(Held {
                grip: px(on_track - top),
                length,
                to: bar.now.at(),
                from: bar.now.at(),
                waits: false,
                apart: false,
                rows: bar.moves.count(),
                looks: 0,
            }));
            window.capture_pointer(bar.lane.id);
            cx.notify(view);
        });

        let (bar, told) = (this.clone(), tell);
        window.on_mouse_event(move |pointer: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            if bar.bar.0.held.borrow().is_none() {
                if bar.lane.is_hovered(window) != bar.bar.0.is_over.get() {
                    cx.notify(view);
                }
                return;
            }
            // Let go outside the window, where nobody said so.
            if pointer.pressed_button != Some(MouseButton::Left) {
                return bar.let_go(view, window, cx);
            }
            if let Some(held) = bar.bar.0.held.borrow_mut().as_mut() {
                let room = (track - held.length).max(1.0);
                let to = f32::from(pointer.position.y - top - held.grip) / room;
                held.to = to.clamp(0.0, 1.0);
                held.looks = 0;
                let before = bar.now.moved(held.from, held.to);
                bar.moves.go_to(before, &bar.now);
            }
            told(cx);
        });

        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && this.bar.0.held.borrow().is_some() {
                this.let_go(view, window, cx);
            }
        });
    }

    fn let_go(&self, view: EntityId, window: &mut Window, cx: &mut App) {
        self.bar.0.held.take();
        window.release_pointer();
        cx.notify(view);
    }
}
