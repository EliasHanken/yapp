//! The box of a choice that is on or off: a tick on the accent fill when on, an empty
//! outline when off. The caller makes the row around it the control (its role, name and
//! state, and what a click does).

use gpui::{Div, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px};

use crate::icons::{Icon, icon};
use crate::theme::Theme;

/// The box, `checked` or not.
pub fn check_box(t: &Theme, checked: bool) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(3.0))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .border_color(if checked { c.accent_strong } else { c.muted })
        // A tick on the fill, so on reads as on alone and greyed out (#119).
        .when(checked, |d| {
            d.bg(c.accent_strong)
                .child(icon(Icon::Check, 12.0, c.on_strong))
        })
}
