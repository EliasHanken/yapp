//! How far a notch of a mouse wheel goes. A trackpad says its pixels and is left alone; a wheel
//! says lines, and GPUI makes a line 20 pixels in a list and the text's own line in an area: 60
//! or so for a notch of Windows' and Linux's three lines, and 20 or fewer on a Mac, where a slow
//! notch is one line at most. That's about half of what the same notch does in a browser. Here a
//! line is as long everywhere.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{DispatchPhase, Hitbox, Pixels, ScrollDelta, ScrollEvent, ScrollHandle, Window, px};

use super::Moves;

/// How far a line of the wheel goes: 100 pixels a notch where that's three lines.
pub(super) const LINE: f32 = if cfg!(target_os = "macos") {
    40.0
} else {
    100.0 / 3.0
};
/// A line in a list, as GPUI has it (`elements/list.rs`).
const IN_A_LIST: f32 = 20.0;

/// Does `paint`, of what scrolls by `moves`, and has each notch over `on` go as far as it should.
/// The last one painted hears the wheel first, so what's asked for before `paint` is heard once
/// that has moved.
pub(super) fn with_longer_lines(
    moves: &Moves,
    on: &Hitbox,
    window: &mut Window,
    paint: impl FnOnce(&mut Window),
) {
    match moves {
        Moves::Area(scroll) => in_an_area(scroll, on, window, paint),
        Moves::Rows(..) => {
            in_a_list(moves, on, window);
            paint(window);
        }
    }
}

/// Whether it's a notch over `on`.
fn is_notch(wheel: &ScrollEvent, phase: DispatchPhase, on: &Hitbox, window: &Window) -> bool {
    phase == DispatchPhase::Bubble && !wheel.delta.precise() && on.should_handle_scroll(window)
}

/// From where it was before the notch, whatever that did.
fn in_an_area(
    scroll: &ScrollHandle,
    on: &Hitbox,
    window: &mut Window,
    paint: impl FnOnce(&mut Window),
) {
    let before = Rc::new(Cell::new(None::<Pixels>));
    let (was, place, over) = (before.clone(), scroll.clone(), on.clone());
    let view = window.current_view();
    window.on_mouse_event(move |wheel: &ScrollEvent, phase, window, cx| {
        let by = wheel.delta.pixel_delta(px(LINE)).y;
        if !is_notch(wheel, phase, &over, window) || by == px(0.0) {
            return;
        }
        if let Some(was) = was.take() {
            let mut at = place.offset();
            at.y = (was + by).clamp(-place.max_offset().y, px(0.0));
            place.set_offset(at);
            cx.notify(view);
        }
    });
    paint(window);
    let (place, over) = (scroll.clone(), on.clone());
    window.on_mouse_event(move |wheel: &ScrollEvent, phase, window, _| {
        let is_here = is_notch(wheel, phase, &over, window);
        before.set(is_here.then(|| place.offset().y));
    });
}

/// A list goes by all the notches since it was last drawn, from where it was then, so what's
/// missing counts from there too.
fn in_a_list(moves: &Moves, on: &Hitbox, window: &mut Window) {
    let (moves, over) = (moves.clone(), on.clone());
    let view = window.current_view();
    let mut since_drawn = ScrollDelta::default();
    window.on_mouse_event(move |wheel: &ScrollEvent, phase, window, cx| {
        if !is_notch(wheel, phase, &over, window) {
            return;
        }
        since_drawn = since_drawn.coalesce(wheel.delta);
        let by = since_drawn.pixel_delta(px(LINE - IN_A_LIST)).y;
        if by != px(0.0) {
            moves.further(-by);
            cx.notify(view);
        }
    });
}
