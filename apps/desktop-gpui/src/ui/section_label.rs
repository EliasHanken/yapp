//! The small heading over a group of rows or settings ("Channels", "Input"): 11.5 px,
//! muted, in sentence case. Add a [`heading_button`] as a child for the group's action
//! (New channel); it sits at the end of the line.

use gpui::{Div, FontWeight, ParentElement as _, SharedString, Stateful, Styled as _, div, px};

use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;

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

/// The button at the end of a heading: 24 px to hit, the least WCAG 2.5.8 asks for, in the
/// room of 20, so the heading is no taller for it.
pub fn heading_button(
    id: &'static str,
    glyph: Icon,
    label: &'static str,
    t: &Theme,
) -> Stateful<Div> {
    icon_button(id, glyph, label, t).size(px(24.0)).m(px(-2.0))
}
