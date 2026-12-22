//! What a page or list shows when it has nothing to show (no messages yet, nothing
//! found, couldn't load): an icon, one calm line, and a hint of what to do next.
//! Centred in the space it's given.

use gpui::{Div, FontWeight, ParentElement as _, SharedString, Stateful, Styled as _, div, px};

use crate::icons::{Icon, icon};
use crate::theme::Theme;

pub fn empty_state(
    glyph: Icon,
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: &Theme,
) -> Div {
    let c = t.colors;
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(Theme::space(2))
        .p(Theme::space(6))
        .child(icon(glyph, 20.0, c.muted))
        .child(
            div()
                .text_size(px(t.size.body))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.soft)
                .child(title.into()),
        )
        .children(hint.map(|hint| {
            div()
                .max_w(px(360.0))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(hint)
        }))
}

/// Under an [`empty_state`]: what can be done about it, the main thing first. Nothing
/// when there's nothing you may do.
pub fn moves_row(buttons: impl IntoIterator<Item = Stateful<Div>>) -> Option<Div> {
    let mut buttons = buttons.into_iter().peekable();
    buttons.peek()?;
    Some(
        div()
            .mt(Theme::space(2))
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(Theme::space(2))
            .children(buttons),
    )
}
