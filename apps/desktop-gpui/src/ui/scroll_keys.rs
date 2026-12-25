//! Reading on with the keys: ↑ and ↓ move what scrolls by a line, Page Up and Page Down by
//! most of what's shown, Home and End all the way.

use gpui::{InteractiveElement, ScrollHandle, Window, actions, px};

actions!(
    yapp,
    [LineUp, LineDown, ScreenUp, ScreenDown, ToTop, ToBottom]
);

/// Where the keys work: an element with [`scrolls`] says so in its key context.
pub(crate) const KEY_CONTEXT: &str = "ScrollKeys";

/// How far an arrow key moves it, and how much of what's shown Page Up and Down do.
pub(crate) const A_LINE: f32 = 40.0;
const A_SCREEN: f32 = 0.85;

/// `el` hears the keys and moves what's in `scroll`, as far as it goes.
pub(crate) fn scrolls<E: InteractiveElement>(el: E, scroll: &ScrollHandle) -> E {
    let line = |lines: f32| moves(scroll, move |_| A_LINE * lines);
    let screen = |screens: f32| moves(scroll, move |shown| shown * A_SCREEN * screens);
    // Further than anything is long: it stops at the end.
    let end = |way: f32| moves(scroll, move |_| way * 1e7);
    let (top, bottom) = (end(-1.0), end(1.0));
    let (up, down) = (line(-1.0), line(1.0));
    let (screen_up, screen_down) = (screen(-1.0), screen(1.0));
    el.on_action(move |_: &LineUp, window, _| up(window))
        .on_action(move |_: &LineDown, window, _| down(window))
        .on_action(move |_: &ScreenUp, window, _| screen_up(window))
        .on_action(move |_: &ScreenDown, window, _| screen_down(window))
        .on_action(move |_: &ToTop, window, _| top(window))
        .on_action(move |_: &ToBottom, window, _| bottom(window))
}

/// Moves by what `by` says of the height that's shown.
fn moves(
    scroll: &ScrollHandle,
    by: impl Fn(f32) -> f32 + 'static,
) -> impl Fn(&mut Window) + 'static {
    let scroll = scroll.clone();
    move |window| {
        let mut at = scroll.offset();
        let by = px(by(f32::from(scroll.bounds().size.height)));
        at.y = (at.y - by).clamp(-scroll.max_offset().y, px(0.0));
        scroll.set_offset(at);
        window.refresh();
    }
}
