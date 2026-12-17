//! A key and its value on one line, the key in a fixed column so a list of them lines
//! up: "Topic  Everything about the dev build". For facts about one thing, as in the
//! Details panel; put several in a [`property_list`].

use gpui::{Div, IntoElement, ParentElement as _, SharedString, Styled as _, div, px};

use crate::theme::Theme;

/// How wide the key column is.
const KEY_WIDTH: f32 = 84.0;

/// The rows, spaced evenly.
pub fn property_list(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .text_size(px(t.size.body))
}

/// `key`, muted, then `value`.
pub fn property_row(key: impl Into<SharedString>, value: impl IntoElement, t: &Theme) -> Div {
    div()
        .flex()
        .items_start()
        .gap(Theme::space(2))
        .child(
            div()
                .flex_none()
                .w(px(KEY_WIDTH))
                .text_color(t.colors.muted)
                .child(key.into()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(t.colors.text)
                .child(value),
        )
}
