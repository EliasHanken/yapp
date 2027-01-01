//! What the main area shows to someone in no workspace yet (for example, just signed up
//! with an invite that named none): the ways to begin, so
//! the app never opens on an empty screen.

/// Is the welcome shown instead of a channel: no workspace, and nothing else open (a
/// direct message still opens as usual)?
pub fn welcome_shown(workspaces: usize, channel_open: bool) -> bool {
    workspaces == 0 && !channel_open
}

use gpui::{
    Context, Focusable as _, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::first_day::line;
use crate::icons::Icon;
use crate::new_item::NewItem;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::note::note;
use crate::ui::scrollbar::Scrolls as _;

impl Shell {
    pub(crate) fn render_welcome(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // The message box has the keys from the start and isn't drawn here: Tab would do nothing.
        if self.composer.input.focus_handle(cx).is_focused(window) {
            cx.defer_in(window, |this, window, cx| window.focus(&this.focus, cx));
        }
        let t = self.theme;
        let friends = self.client.server_has_friends();
        let hello = format!("Welcome, {}", self.client.user().display_name);
        let ways = match friends {
            true => "First you need some people. There are three ways to begin.",
            false => "First you need some people. There are two ways to begin.",
        };
        let join = primary_button("welcome-join", "Join with a link", true, &t)
            .debug_selector(|| "welcome-join".into())
            .on_click(
                cx.listener(|this, _, window, cx| this.open_new_item(NewItem::Join, window, cx)),
            );
        let create = secondary_button("welcome-create", "Create", &t)
            .debug_selector(|| "welcome-create".into())
            .aria_label("Create a community")
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_new_item(NewItem::Workspace, window, cx)
            }));
        let friend = friends.then(|| {
            let add = secondary_button("welcome-friend", "Add friend", &t)
                .debug_selector(|| "welcome-friend".into())
                .on_click(cx.listener(|this, _, window, cx| this.add_friend(window, cx)));
            let about = "By their exact username.";
            line(Icon::AddFriend, "Add a friend", about, add, &t)
        });
        let about = "Paste the link that somebody sent you.";
        let join = line(Icon::Link, "I have an invite", about, join, &t);
        let about = "A place with channels and voice rooms.";
        let create = line(Icon::Add, "Start a community", about, create, &t);
        let lines = div()
            .id("ways-to-begin")
            .role(Role::List)
            .aria_label("Ways to begin")
            .mt(Theme::space(3))
            .child(join)
            .child(create)
            .children(friend);
        let page = div()
            .w_full()
            .max_w(px(560.0))
            .flex_none()
            .m_auto()
            .p(Theme::space(6))
            .child(
                div()
                    .id("welcome-hello")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(hello.clone())
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(hello),
            )
            .child(note(ways, &t).mt(Theme::space(1)))
            .child(lines);
        div()
            .id("welcome")
            .size_full()
            .flex()
            .flex_col()
            .child(page)
            .scrolls(&t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_welcome_shows_only_without_a_workspace_or_an_open_conversation() {
        assert!(welcome_shown(0, false), "nothing to show otherwise");
        assert!(!welcome_shown(0, true), "a direct message is open");
        assert!(!welcome_shown(1, false));
    }
}
