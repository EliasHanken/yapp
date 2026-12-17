//! A key in a small frame ("Esc", "⌘J"), for hints beside what it does: the reply
//! line's way out, the palette's footer. Its words come from [`super::shortcut`].

use gpui::{Div, ParentElement as _, Styled as _, div, px};

use crate::theme::Theme;

/// `keys` (as GPUI writes key bindings, `"escape"`, `"mod-j"`) in a frame.
pub fn keycap(keys: &str, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .px(px(4.0))
        .rounded(px(t.radius.xs))
        .border_1()
        .border_color(c.line)
        .text_size(px(t.size.caption - 0.5))
        .text_color(c.muted)
        .child(super::shortcut::label(keys))
}
