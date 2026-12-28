//! The line under the channel header while the app can't reach its server (#181):
//! what's wrong, that it's being dealt with, and what still works. Announced as a
//! status, so a screen reader hears it once when it appears.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::ConnectionState;

use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::say;

/// What the banner says for `state`; `None` when there's nothing to say.
/// `fixture`: the offline sample data, which never connects.
pub fn text(fixture: bool, state: &ConnectionState) -> Option<&'static str> {
    if fixture {
        return Some("Offline fixture: nothing is sent; new messages stay pending.");
    }
    match state {
        ConnectionState::Offline { .. } => Some(
            "Can't reach the server. Reconnecting… Saved messages are shown, and what you \
             send goes out once it's back.",
        ),
        ConnectionState::AuthExpired => Some("Signing out…"),
        ConnectionState::Online | ConnectionState::Connecting => None,
    }
}

/// The banner for `state`, if there is one.
pub fn banner(t: &Theme, fixture: bool, state: &ConnectionState) -> Option<AnyElement> {
    let says = text(fixture, state)?;
    let c = t.colors;
    let line = div().id("offline-banner").role(Role::Status);
    Some(
        say::politely(line, says)
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .py(Theme::space(2))
            .bg(c.sidebar)
            .border_b_1()
            .border_color(c.line)
            .text_size(px(t.size.small))
            .text_color(c.soft)
            .child(icon(Icon::Offline, 14.0, c.warning))
            .child(div().min_w_0().child(says))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use super::*;
    use crate::a11y_tree;

    #[test]
    fn it_says_nothing_while_connected_or_connecting() {
        assert_eq!(text(false, &ConnectionState::Online), None);
        assert_eq!(text(false, &ConnectionState::Connecting), None);
    }

    #[test]
    fn offline_it_says_the_server_cant_be_reached_and_sends_wait() {
        let says = text(false, &ConnectionState::Offline { retry_in_ms: 800 }).unwrap();
        assert!(says.contains("Can't reach the server"), "{says}");
        assert!(says.contains("Reconnecting"), "{says}");
        assert!(says.contains("send"), "{says}");
    }

    #[test]
    fn the_offline_fixture_says_it_never_connects() {
        let says = text(true, &ConnectionState::Online).unwrap();
        assert!(says.starts_with("Offline fixture"), "{says}");
    }

    struct Main;

    impl Render for Main {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div().children(banner(
                &t,
                false,
                &ConnectionState::Offline { retry_in_ms: 0 },
            ))
        }
    }

    #[gpui::test]
    fn offline_it_is_a_status_named_by_what_it_says(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Main);
        let tree = a11y_tree::tree(cx);
        let status = tree.one("Status");
        let says = text(false, &ConnectionState::Offline { retry_in_ms: 0 });
        assert_eq!(status.label.as_deref(), says);
        assert_eq!(status.live.as_deref(), Some("Polite"));
    }
}
