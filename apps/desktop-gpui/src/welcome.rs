//! What the main area shows to someone in no workspace yet (for example, just signed up
//! with an invite that named none): a way to create one or to join one with a link, so
//! the app never opens on an empty screen.

/// Is the welcome shown instead of a channel: no workspace, and nothing else open (a
/// direct message still opens as usual)?
pub fn welcome_shown(workspaces: usize, channel_open: bool) -> bool {
    workspaces == 0 && !channel_open
}

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};

use crate::new_item::NewItem;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};

impl Shell {
    pub(crate) fn render_welcome(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(3))
            .p(Theme::space(6))
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("You're not in a workspace yet"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_color(c.muted)
                    .text_center()
                    .child(
                        "Start one for your team or friends, or join one with an invite link \
                         someone sent you.",
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .mt(Theme::space(2))
                    .child(
                        primary_button("welcome-create", "Create a workspace", true, &t).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_new_item(NewItem::Workspace, window, cx)
                            }),
                        ),
                    )
                    .child(
                        secondary_button("welcome-join", "Join with a link", &t).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_new_item(NewItem::Join, window, cx)
                            }),
                        ),
                    ),
            )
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
