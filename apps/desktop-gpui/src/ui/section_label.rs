//! The small heading over a group of rows or settings ("Channels", "Input"): 11.5 px,
//! muted, in sentence case. Add an icon button as a child for the group's action (New
//! channel); it sits at the end of the line.

use gpui::{Div, FontWeight, ParentElement as _, SharedString, Styled as _, div, px};

use crate::theme::Theme;

pub fn section_label(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(Theme::space(2))
        .text_size(px(t.size.caption))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.colors.muted)
        .child(text.into())
}
