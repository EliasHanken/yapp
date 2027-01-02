//! Replies: answer a message from its actions, see "Replying to …" above the composer,
//! and on each reply a quote of the original that jumps to it when clicked. The quote
//! comes from what this device holds, so it follows the original's edits and deletion.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder,
    px,
};
use yapp_client_core::cache::Quote;
use yapp_protocol::http::AttachmentDto;

use crate::composer::ComposeTarget;
use crate::files_said::files_said;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;

/// How much of the original a quote shows.
const EXCERPT_CHARS: usize = 90;

/// A quote's parts: who wrote the original (if known) and what to show of it, unless the
/// original is `folded` as from someone you blocked.
pub fn quote_text(quote: &Quote, folded: bool) -> (Option<String>, String) {
    match &quote.held {
        Some(_) if folded => (None, "Message from someone you blocked".into()),
        None => (None, "Replying to an earlier message".into()),
        Some(q) if q.deleted => (None, "The original message was deleted".into()),
        Some(q) => (
            Some(q.author.display_name.clone()),
            preview(&q.body, &q.files, q.gif),
        ),
    }
}

/// What to show of a message with `body`, `files` and maybe a GIF.
pub(crate) fn preview(body: &str, files: &[AttachmentDto], gif: bool) -> String {
    match (excerpt(body), files_said(files)) {
        (text, _) if !text.is_empty() => text,
        (_, Some(files)) => files,
        (_, None) if gif => "GIF".into(),
        (_, None) => "No text".into(),
    }
}

impl Shell {
    /// Stop answering. Returns whether a reply was being written.
    pub(crate) fn cancel_reply(&mut self, target: ComposeTarget, cx: &mut Context<Self>) -> bool {
        let was = self
            .composer_mut(target)
            .and_then(|c| c.take_reply())
            .is_some();
        if was {
            cx.notify();
        }
        was
    }

    /// The reply line at the top of the composer: an accent bar, who and what it
    /// answers, where it goes (`reply_place.rs`), and Esc (or a click on ×) to stop.
    pub(crate) fn render_reply_bar(
        &self,
        composer: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let answer = self.composer(composer)?.replying_to()?;
        let target = &answer.message;
        let in_thread = (answer.thread_root()).filter(|_| !self.is_order(composer));
        let whereabouts = match in_thread {
            Some(_) => " in a thread",
            None => "",
        };
        let t = self.theme;
        let c = t.colors;
        Some(
            div()
                .id("reply-bar")
                .role(Role::Status)
                .aria_label(SharedString::from(format!(
                    "Replying to {}{whereabouts}: {}",
                    target.author, target.snippet
                )))
                .aria_description("Escape cancels")
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(3))
                .pt(px(10.0))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(
                    div()
                        .flex_none()
                        .w(px(2.0))
                        .h(px(16.0))
                        .rounded(px(1.0))
                        .bg(c.accent),
                )
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.soft)
                        .child(target.author.clone()),
                )
                .child("·")
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(target.snippet.clone()),
                )
                .children(self.render_reply_place(composer, cx))
                .child(
                    reply_cancel(&t).on_click(cx.listener(move |this, _, _, cx| {
                        this.cancel_reply(composer, cx);
                    })),
                )
                .into_any_element(),
        )
    }

    /// The quote above a reply's text; clicking it goes to the original.
    pub(crate) fn render_quote(
        &self,
        local_id: i64,
        quote: &Quote,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (author, text) = quote_text(quote, self.quotes_hidden_event(quote));
        let quote = quote.clone();
        div()
            .id(("quote", local_id as u64 as usize))
            .debug_selector(|| "quote".to_owned())
            .role(Role::Link)
            .aria_label(format!("Go to the message this answers: {text}"))
            .map(reachable)
            // A chip above the answer: a hairline frame with the reply mark, the author
            // and the first words; it lights under the pointer (#166).
            .flex()
            .flex_none()
            .self_start()
            .items_center()
            .gap(Theme::space(1))
            .max_w_full()
            .overflow_hidden()
            .mb(px(2.0))
            .px(Theme::space(2))
            .py(px(1.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(c.line)
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .cursor_pointer()
            .hover(|s| s.text_color(c.text).bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(icon(Icon::Reply, 12.0, c.soft))
            .when_some(author, |d, name| {
                d.child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            })
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(text),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_quote(&quote, cx)))
            .into_any_element()
    }

    /// Whether `quote` is of an event that's hidden, and not unfolded.
    fn quotes_hidden_event(&self, quote: &Quote) -> bool {
        let Some(held) = &quote.held else {
            return false;
        };
        let hidden = (held.event.as_ref()).is_some_and(|e| self.client.event_is_hidden(e));
        hidden && !self.shown_anyway.contains(&held.local_id)
    }

    fn go_to_quote(&mut self, quote: &Quote, cx: &mut Context<Self>) {
        match (&quote.held, quote.seq, self.channel) {
            (Some(held), _, _) if !held.deleted => self.reveal_row(held.local_id, cx),
            (None, Some(seq), Some(channel)) => self.reveal_remote(channel, quote.id, seq, cx),
            _ => return,
        }
        cx.notify();
    }
}

/// The first line of `body` as it shows (formatting markup taken out), cut to
/// [`EXCERPT_CHARS`] characters.
pub fn excerpt(body: &str) -> String {
    let shown = yapp_client_core::format::rendered(body).text;
    let line = shown.trim().lines().next().unwrap_or_default();
    match line.char_indices().nth(EXCERPT_CHARS) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_owned(),
    }
}

/// Stop replying, by pointer: a small ×. The tool row already says Esc does it, so
/// the key isn't drawn twice.
fn reply_cancel(t: &Theme) -> gpui::Stateful<gpui::Div> {
    let cancel = IconButton::new("reply-cancel", Icon::Close, "Don't reply");
    let cancel = cancel.shortcut(keys::LEAVE_TEXT.shown()).build(t);
    cancel.size(px(20.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_said::testing::photo;
    use yapp_client_core::cache::Quoted;
    use yapp_domain::{MessageId, UserId};
    use yapp_protocol::http::UserDto;

    fn quote(held: Option<(&str, bool, usize)>) -> Quote {
        quote_of(held.map(|(body, deleted, files)| (body, deleted, files, false)))
    }

    fn quote_of(held: Option<(&str, bool, usize, bool)>) -> Quote {
        Quote {
            id: MessageId::new(),
            seq: None,
            held: held.map(|(body, deleted, files, gif)| Quoted {
                local_id: 1,
                author: UserDto {
                    id: UserId::new(),
                    username: "alice".into(),
                    display_name: "Alice".into(),
                    avatar: None,
                    bot: false,
                },
                body: body.into(),
                deleted,
                files: (0..files).map(|_| photo()).collect(),
                gif,
                event: None,
            }),
        }
    }

    struct Cancel;

    impl gpui::Render for Cancel {
        fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(reply_cancel(&Theme::load(false)))
        }
    }

    #[gpui::test]
    fn the_reply_line_stops_with_a_close_button_not_a_second_esc(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Cancel);
        let tree = crate::a11y_tree::tree(cx);
        let button = tree.one("Button");
        assert_eq!(button.label.as_deref(), Some("Don't reply"));
        assert!(tree.with_role("Button").len() == 1, "nothing else drawn");
    }

    #[test]
    fn a_quote_says_who_and_what_or_why_not() {
        assert_eq!(
            quote_text(&quote(Some(("lunch?", false, 0))), false),
            (Some("Alice".into()), "lunch?".into())
        );
        assert_eq!(
            quote_text(&quote(Some(("", false, 2))), false),
            (Some("Alice".into()), "2 photos".into())
        );
        assert_eq!(
            quote_text(&quote(Some(("", false, 1))), false),
            (Some("Alice".into()), "Photo".into())
        );
        assert_eq!(
            quote_text(&quote_of(Some(("", false, 0, true))), false),
            (Some("Alice".into()), "GIF".into())
        );
        assert_eq!(
            quote_text(&quote(Some(("", true, 0))), false),
            (None, "The original message was deleted".into())
        );
        assert_eq!(
            quote_text(&quote(None), false),
            (None, "Replying to an earlier message".into())
        );
    }

    #[test]
    fn an_excerpt_is_the_first_line_cut_short() {
        assert_eq!(excerpt("  hi\nthere"), "hi");
        assert_eq!(
            excerpt("**so** [this](https://a.example)"),
            "so this",
            "as it shows"
        );
        assert_eq!(excerpt(&"é".repeat(100)), format!("{}…", "é".repeat(90)));
        assert_eq!(excerpt(&"a".repeat(90)), "a".repeat(90), "exactly fits");
    }
}
