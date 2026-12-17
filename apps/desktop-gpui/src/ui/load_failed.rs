//! What a page shows when it couldn't load what it shows (the server didn't answer):
//! why, and a Try again button. Centred in the space it's given, like
//! [`empty_state`](super::empty_state::empty_state).

use gpui::{
    Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, div,
};

use super::button::secondary_button;
use super::empty_state::empty_state;
use crate::icons::Icon;
use crate::theme::Theme;

/// The page: `message` (why it couldn't load), announced as an alert, over `retry`.
pub fn load_failed(
    message: impl Into<SharedString>,
    retry: impl IntoElement,
    t: &Theme,
) -> Stateful<Div> {
    let message = message.into();
    div()
        .id("load-failed")
        .role(Role::Alert)
        .aria_label(message.clone())
        .flex_1()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .child(empty_state(Icon::Failed, message, None, t)),
        )
        .child(div().flex().justify_center().child(retry))
}

/// The Try again button, for the caller to add `.on_click` (load again).
pub fn retry_button(id: impl Into<ElementId>, t: &Theme) -> Stateful<Div> {
    secondary_button(id, "Try again", t)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use super::*;
    use crate::a11y_tree;
    use crate::theme::Theme;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            load_failed(
                "Can't reach the server. Is the server running?",
                retry_button("devices-retry", &t),
                &t,
            )
        }
    }

    #[gpui::test]
    fn it_says_why_as_an_alert_and_offers_try_again(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        cx.run_until_parked();
        let tree = a11y_tree::tree(cx);
        assert_eq!(
            tree.one("Alert").label.as_deref(),
            Some("Can't reach the server. Is the server running?")
        );
        assert_eq!(tree.one("Button").label.as_deref(), Some("Try again"));
    }
}
