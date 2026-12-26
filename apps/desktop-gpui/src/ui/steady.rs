//! A button that turns up under the pointer, at the end of the row it's on or in a card
//! over it, can be pressed by someone who meant what was there before. Where that would
//! open their microphone, or hang up on someone, a press counts only once the button has
//! been there to be seen.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, RenderOnce, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, canvas,
};

/// A press sooner than this was on its way before the button could be seen.
const SEEN_AFTER: Duration = Duration::from_millis(400);

/// Where a button is, and since when.
#[derive(Clone, Copy)]
struct Shown {
    at: Bounds<Pixels>,
    since: Instant,
}

/// Whether a button has been showing in one place long enough to be pressed on purpose.
/// Kept for as long as it shows.
#[derive(Clone, Default)]
pub struct Steady {
    shown: Rc<Cell<Option<Shown>>>,
    /// The last press went down on a button that had been seen.
    meant: Rc<Cell<bool>>,
}

impl Steady {
    /// `button`, watched: ask [`Steady::meant`] when it's clicked.
    pub fn watch(&self, button: Stateful<Div>) -> Stateful<Div> {
        let (drawn, pressed) = (self.clone(), self.clone());
        let place = canvas(move |at, _, cx| drawn.drawn(at, now(cx)), |_, _, _, _| {});
        button
            .relative()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| pressed.pressed(now(cx)))
            .child(
                place
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .into_any_element(),
            )
    }

    /// Whether `click` was for the button. One from the keyboard always is: the button
    /// had the keys. The second half of a double click isn't, as the first had another
    /// aim, nor is a click that brings the window to the front.
    pub fn meant(&self, click: &ClickEvent) -> bool {
        match click {
            ClickEvent::Keyboard(_) => true,
            ClickEvent::Mouse(press) => {
                let alone = press.down.click_count == 1 && !press.down.first_mouse;
                self.meant.take() && alone
            }
            ClickEvent::Touch(_) => false,
        }
    }

    /// Whether it was drawn over `point`.
    pub fn is_at(&self, point: Point<Pixels>) -> bool {
        self.shown
            .get()
            .is_some_and(|shown| shown.at.contains(&point))
    }

    /// It isn't showing any more.
    pub fn gone(&self) {
        self.shown.set(None);
    }

    /// Drawn at `at`; somewhere else than before, it has only just turned up there.
    fn drawn(&self, at: Bounds<Pixels>, now: Instant) {
        if self.shown.get().is_none_or(|shown| shown.at != at) {
            self.shown.set(Some(Shown { at, since: now }));
        }
    }

    fn pressed(&self, now: Instant) {
        let seen = |shown: Shown| now.duration_since(shown.since) >= SEEN_AFTER;
        self.meant.set(self.shown.get().is_some_and(seen));
    }
}

/// `button`, which does `on_click` only when it was meant, and is no press on what it's in.
/// It's watched by itself for as long as it's drawn: `id` says whose button it is, not where.
pub fn steady_button(
    id: impl Into<ElementId>,
    button: Stateful<Div>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> SteadyButton {
    SteadyButton {
        id: id.into(),
        button,
        on_click: Box::new(on_click),
    }
}

type OnPress = Box<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SteadyButton {
    id: ElementId,
    button: Stateful<Div>,
    on_click: OnPress,
}

impl RenderOnce for SteadyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let steady = window.use_keyed_state(self.id, cx, |_, _| Steady::default());
        let steady = steady.read(cx).clone();
        let on_click = self.on_click;
        (steady.watch(self.button)).on_click(move |click, window, cx| {
            cx.stop_propagation();
            if steady.meant(click) {
                on_click(window, cx);
            }
        })
    }
}

fn now(cx: &App) -> Instant {
    cx.background_executor().now()
}

#[cfg(test)]
mod tests {
    use gpui::{KeyboardClickEvent, MouseClickEvent, MouseDownEvent, point, px, size};

    use super::*;

    fn click(change: impl FnOnce(&mut MouseDownEvent)) -> ClickEvent {
        let mut press = MouseClickEvent::default();
        press.down.click_count = 1;
        change(&mut press.down);
        ClickEvent::Mouse(press)
    }

    fn place(top: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.0), px(top)), size(px(50.0), px(20.0)))
    }

    /// Drawn at `drawn` and pressed `after` that.
    fn pressed_after(after: Duration, drawn: Bounds<Pixels>) -> (Steady, Instant) {
        let (steady, start) = (Steady::default(), Instant::now());
        steady.drawn(drawn, start);
        steady.pressed(start + after);
        (steady, start)
    }

    #[test]
    fn a_press_counts_once_the_button_could_be_seen() {
        let (early, _) = pressed_after(Duration::from_millis(399), place(0.0));
        assert!(!early.meant(&click(|_| {})));
        let (seen, _) = pressed_after(SEEN_AFTER, place(0.0));
        assert!(seen.meant(&click(|_| {})));
        assert!(!seen.meant(&click(|_| {})), "each press for itself");
    }

    #[test]
    fn a_button_that_moved_or_came_back_has_only_just_turned_up() {
        let (steady, start) = pressed_after(SEEN_AFTER, place(0.0));
        steady.drawn(place(24.0), start + SEEN_AFTER);
        steady.pressed(start + SEEN_AFTER);
        assert!(!steady.meant(&click(|_| {})), "moved");
        steady.gone();
        steady.pressed(start + SEEN_AFTER * 3);
        assert!(!steady.meant(&click(|_| {})), "gone");
    }

    #[test]
    fn a_double_click_or_one_that_raises_the_window_was_meant_for_something_else() {
        for change in [
            (|down| down.click_count = 2) as fn(&mut MouseDownEvent),
            |down| down.first_mouse = true,
        ] {
            let (steady, _) = pressed_after(SEEN_AFTER, place(0.0));
            assert!(!steady.meant(&click(change)));
        }
    }

    #[test]
    fn the_keyboard_always_means_it() {
        let keys = ClickEvent::Keyboard(KeyboardClickEvent::default());
        assert!(Steady::default().meant(&keys));
    }
}
