//! The What's new sheet: a version's notes, calm and short, with "Got it". Escape
//! closes it too (the Shell's `CloseTopmost`, as for every dialog).

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};

use super::notes::{Block, blocks};
use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::{button, over_buttons};

/// "Got it" was pressed.
pub(crate) struct GotIt;

pub(crate) struct WhatsNewSheet {
    theme: Theme,
    version: String,
    blocks: Vec<Block>,
    focus: FocusHandle,
}

impl EventEmitter<GotIt> for WhatsNewSheet {}

impl Focusable for WhatsNewSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WhatsNewSheet {
    /// The sheet for `version`'s `notes` (Markdown).
    pub(crate) fn new(theme: Theme, version: &str, notes: &str, cx: &mut Context<Self>) -> Self {
        WhatsNewSheet {
            theme,
            version: version.to_owned(),
            blocks: blocks(notes),
            focus: cx.focus_handle(),
        }
    }
}

impl Render for WhatsNewSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let body = self
            .blocks
            .iter()
            .enumerate()
            .map(|(i, block)| match block {
                Block::Heading(text) => div()
                    .id(("whats-new-block", i))
                    .role(Role::Heading)
                    .aria_label(text.clone())
                    .pt(Theme::space(1))
                    .text_color(c.text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text.clone()),
                Block::Point(text) => div()
                    .id(("whats-new-block", i))
                    .role(Role::ListItem)
                    .aria_label(text.clone())
                    .flex()
                    .gap(Theme::space(2))
                    .child(div().flex_none().text_color(c.muted).child("•"))
                    .child(div().flex_1().min_w_0().child(text.clone())),
                Block::Paragraph(text) => div()
                    .id(("whats-new-block", i))
                    .role(Role::Note)
                    .aria_label(text.clone())
                    .text_color(c.muted)
                    .child(text.clone()),
            });
        let title = SharedString::from(format!("What's new in YAPP {}", self.version));
        form::trap_focus(div().id("whats-new"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(440.0))
            // In a low window the notes scroll, and the button stays.
            .max_h(over_buttons::room(window))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(Icon::Actions, t.layout.icon, c.accent_text))
                    .child(
                        div()
                            .text_size(px(t.size.title))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    ),
            )
            .child(
                div()
                    .id("whats-new-notes")
                    .debug_selector(|| "whats-new-notes".to_owned())
                    .flex_initial()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .max_h(px(360.0))
                    .children(body)
                    .scrolls(&t),
            )
            .child(
                div().flex_none().flex().justify_end().child(
                    div()
                        .debug_selector(|| "whats-new-got-it".to_owned())
                        .child(
                            button::primary_button("whats-new-got-it", "Got it", true, &t)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(GotIt))),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::a11y_tree;

    #[gpui::test]
    fn a_screen_reader_gets_the_notes_themselves(cx: &mut TestAppContext) {
        let notes = "## Calls\n\nThey start sooner.\n\n- **Faster** calls\n";
        let (_, cx) =
            cx.add_window_view(|_, cx| WhatsNewSheet::new(Theme::load(true), "9.9", notes, cx));
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Heading", "Calls"));
        assert!(tree.has("ListItem", "Faster calls"));
        tree.explains(&["They start sooner."]);
    }
}
