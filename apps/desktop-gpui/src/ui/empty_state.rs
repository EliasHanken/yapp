//! What a page or list shows when it has nothing to show (no messages yet, nothing
//! found, couldn't load): an icon, one calm line, and a hint of what to do next.
//! Centred in the space it's given.

use gpui::{
    AnyElement, Div, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div, px,
};

use yapp_client_core::{ClientHandle, ConnectionState};

use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::note::note;
use crate::ui::problem::alert;

/// The page. A screen reader finds `hint` in it as a note; the caller names the whole after
/// `title`.
pub fn empty_state(
    glyph: Icon,
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: &Theme,
) -> Div {
    with_icon(glyph, title, noted(hint, t), t)
}

/// In place of an empty list while there's no connection: that it's empty may only mean
/// that nothing was heard. `then` says what's there once there is one.
pub fn not_connected(
    client: &ClientHandle,
    then: &'static str,
    t: &Theme,
) -> Option<Stateful<Div>> {
    const TITLE: &str = "Not connected";
    matches!(client.connection(), ConnectionState::Offline { .. }).then(|| {
        empty_state(Icon::Offline, TITLE, Some(then.into()), t)
            .id("not-connected")
            .role(Role::Status)
            .aria_label(TITLE)
    })
}

/// In place of a page that couldn't be shown: `why`, which a screen reader says at once.
#[track_caller]
pub fn failed_state(why: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let why = why.into();
    let page = with_icon(Icon::Failed, why.clone(), None, t);
    alert(why).flex_1().flex().flex_col().child(page)
}

/// [`empty_state`] with `hint` only drawn: for what has the keys, and says all of it in its name.
pub fn drawn_empty_state(
    glyph: Icon,
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: &Theme,
) -> Div {
    with_icon(glyph, title, hint.map(|hint| hint.into_any_element()), t)
}

fn with_icon(
    glyph: Icon,
    title: impl Into<SharedString>,
    hint: Option<AnyElement>,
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
        .children(words(title, noted(hint, t), t))
}

fn noted(hint: Option<SharedString>, t: &Theme) -> Option<AnyElement> {
    hint.map(|hint| note(hint, t).into_any_element())
}

fn around_words() -> Div {
    div()
        .flex_1()
        // In a row it would else be as wide as its hint wants.
        .min_w_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(Theme::space(2))
}

fn words(
    title: impl Into<SharedString>,
    hint: Option<AnyElement>,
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
            // One that takes two lines is centred too.
            .text_center()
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

#[cfg(test)]
mod tests {
    use gpui::{Context, InteractiveElement as _, IntoElement, Render, TestAppContext, Window};

    use super::*;

    struct InARow;

    impl Render for InARow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let hint = "A hint with so many words that they take more than one line here.";
            let page = empty_state(
                Icon::Code,
                "Nothing yet",
                Some(hint.into()),
                &Theme::load(true),
            );
            let page = page.debug_selector(|| "empty".to_owned());
            div().w(px(240.0)).flex().child(page)
        }
    }

    /// As on Settings' Developer page in the smallest window, where the hint ran out of it.
    #[gpui::test]
    fn its_no_wider_than_the_room_it_has(cx: &mut TestAppContext) {
        let (_view, cx) = cx.add_window_view(|_, _| InARow);
        let drawn = cx.debug_bounds("empty").expect("drawn");
        assert_eq!(drawn.size.width, px(240.0));
    }
}
