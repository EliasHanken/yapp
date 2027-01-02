//! A dialog whose buttons stay in sight: in a window too low for all of it, what's above them
//! scrolls, and goes under a line and a soft edge.

use gpui::{
    AnyElement, App, Bounds, Div, IntoElement, ParentElement as _, Pixels, ScrollHandle,
    Styled as _, Window, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*,
    px,
};

use crate::shell::modal_top;
use crate::theme::Theme;
use crate::ui::in_view::follow;
use crate::ui::scrollbar::Scrolls as _;

/// How high the soft edge is.
const EDGE: f32 = 20.0;

/// The room around a dialog's content, which `parts` scroll through at its top and sides.
const AROUND: u8 = 5;

/// The most height a dialog has in `window`, for its `max_h`.
pub(crate) fn room(window: &Window) -> Pixels {
    window.viewport_size().height - modal_top(window) - Theme::space(5)
}

/// `parts` over `buttons`, for a dialog that's a column, has [`room`] and `Theme::space(5)`
/// around its content. Each of the parts is `in_view`, so the keys bring it into sight.
pub(crate) fn over_buttons(
    id: &'static str,
    scroll: &ScrollHandle,
    parts: Div,
    buttons: impl IntoElement,
    t: &Theme,
) -> [AnyElement; 2] {
    let (c, under) = (t.colors, scroll.clone());
    let edge = canvas(
        |_, _, _| {},
        move |at: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
            if !goes_on(&under) {
                return;
            }
            let soft = linear_gradient(
                180.0,
                linear_color_stop(c.bg.opacity(0.0), 0.0),
                linear_color_stop(c.bg, 1.0),
            );
            window.paint_quad(fill(at, soft));
            let line = Bounds::from_corners(
                point(at.left(), at.bottom() - px(1.0)),
                point(at.right(), at.bottom()),
            );
            window.paint_quad(fill(line, c.line));
        },
    );
    let room = Theme::space(AROUND);
    let above = div()
        .relative()
        .flex_initial()
        .min_h_0()
        .flex()
        .flex_col()
        .mx(-room)
        .mt(-room)
        .child(
            div()
                .on_children_prepainted(follow(scroll))
                .id(id)
                .flex_initial()
                .min_h_0()
                .px(room)
                .pt(room)
                .child(parts)
                .scrolls_with(scroll, t),
        )
        .child(edge.absolute().left_0().right_0().bottom_0().h(px(EDGE)));
    let buttons = div()
        .flex_none()
        .debug_selector(|| "dialog-buttons".to_owned())
        .child(buttons);
    [above.into_any_element(), buttons.into_any_element()]
}

/// Whether there's more to scroll to.
fn goes_on(scroll: &ScrollHandle) -> bool {
    scroll.offset().y > px(1.0) - scroll.max_offset().y
}
