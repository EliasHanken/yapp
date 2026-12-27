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
    around_words()
        .p(Theme::space(6))
        .child(icon(glyph, 20.0, t.colors.muted))
        .children(words(title, hint, t))
}

/// The same where there's little height, such as under a call's stage: the words alone.
pub fn low_empty_state(
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: &Theme,
) -> Div {
    around_words()
        .p(Theme::space(2))
        .children(words(title, hint, t))
}

fn around_words() -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(Theme::space(2))
}

fn words(
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: &Theme,
) -> impl Iterator<Item = Div> {
    let c = t.colors;
    let title = div()
        .text_size(px(t.size.body))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.soft)
        .child(title.into());
    let hint = hint.map(|hint| {
        div()
            .max_w(px(360.0))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child(hint)
    });
    std::iter::once(title).chain(hint)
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
