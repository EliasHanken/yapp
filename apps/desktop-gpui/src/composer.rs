//! Composer: validates locally, queues through client-core, shows errors and delivery
//! hints. Delivery state of sent messages is shown on the rows themselves.

use gpui::{
    Context, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder, px,
};
use yapp_domain::MessageBody;

use std::time::Duration;

use crate::icons::{Icon, icon_button};
use crate::message_list::PENDING_GRACE_MS;
use crate::shell::Shell;
use crate::text_input::MESSAGE_ROW;
use crate::theme::Theme;

/// How to use the composer, shown under it. Pasting covers images copied from
/// anywhere, including a browser, which can't drag them in yet.
const HINT: &str = if cfg!(target_os = "macos") {
    "Enter to send · ↑ to edit your last message · ⌘V or drop to attach images and files"
} else {
    "Enter to send · ↑ to edit your last message · Ctrl+V or drop to attach images and files"
};

impl Shell {
    pub(crate) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let Some(channel) = self.channel else {
            return;
        };
        let text = self.composer.read(cx).text().to_string();
        if !self.pending_files.is_empty() {
            // Check the text before uploading, so a bad draft costs no upload.
            if let Err(e) = MessageBody::parse_optional(&text) {
                self.composer_error = Some(format!("Can't send: {e}"));
                cx.notify();
                return;
            }
            return self.send_with_files(channel, text, window, cx);
        }
        if text.trim().is_empty() {
            return;
        }
        // Validate before clearing, so a rejected draft stays editable.
        if let Err(e) = MessageBody::parse(&text) {
            self.composer_error = Some(format!("Can't send: {e}"));
            cx.notify();
            return;
        }
        self.composer_error = None;
        self.composer.update(cx, |c, cx| c.clear(window, cx));
        let replying_to = self.replying_to.take();
        let reply_to = replying_to.as_ref().map(|r| r.id);
        let job = self.rt.spawn(async move {
            match reply_to {
                Some(to) => client.send_reply(channel, to, &text, Vec::new()).await,
                None => client.send_message(channel, &text).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                let err = match result {
                    Ok(Ok(_)) => None,
                    Ok(Err(e)) => Some(e.to_string()),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(e) = err {
                    s.composer_error = Some(format!("Not queued: {e}"));
                    // Keep answering, unless another reply was begun or the channel
                    // changed meanwhile (a reply answers a message in its own channel).
                    if s.replying_to.is_none() && s.channel == Some(channel) {
                        s.replying_to = replying_to;
                    }
                    cx.notify();
                }
            });
            // Redraw once the grace period is over, so a send that is still in flight
            // then shows "Sending…".
            let grace = Duration::from_millis(PENDING_GRACE_MS as u64 + 20);
            cx.background_executor().timer(grace).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(crate) fn render_composer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let focused = self.composer.focus_handle(cx).is_focused(window);
        let hint = match (&self.composer_error, self.typing_line()) {
            (Some(e), _) => div().text_color(c.danger).child(e.clone()),
            (None, Some(typing)) => div().text_color(c.ink).child(typing),
            (None, None) => div().text_color(c.ink_muted).child(HINT),
        };
        div()
            .flex_none()
            .px(Theme::space(4))
            .pb(Theme::space(3))
            .when(!self.pending_files.is_empty(), |d| {
                d.child(self.render_pending_files(cx))
            })
            .children(self.render_reply_bar(cx))
            .children(self.render_shortcode_matches(cx))
            .children(self.render_mention_matches(cx))
            .children(self.render_sticker_suggestions(cx))
            .child(
                // A group: the message input inside is the text field assistive technology
                // edits, between the attach and GIF buttons.
                div()
                    .id("composer")
                    .role(Role::Group)
                    .aria_label("Message composer")
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(if focused { c.focus_ring } else { c.line })
                    .bg(c.surface_base)
                    .text_size(px(t.size.body))
                    .line_height(px(MESSAGE_ROW))
                    .flex()
                    .items_start()
                    .gap(Theme::space(2))
                    .child(
                        icon_button("attach", Icon::Attach, "Attach files", &t)
                            .size(px(MESSAGE_ROW))
                            .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                    )
                    .child(div().flex_1().min_w_0().child(self.composer.clone()))
                    .child(
                        icon_button("composer-gifs", Icon::Gif, "GIFs", &t)
                            .size(px(MESSAGE_ROW))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_gif_picker(window, cx)),
                            ),
                    )
                    .child(
                        icon_button("composer-stickers", Icon::Sticker, "Stickers", &t)
                            .size(px(MESSAGE_ROW))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_sticker_picker(window, cx)
                            })),
                    )
                    .child(
                        icon_button("composer-emoji", Icon::Emoji, "Emoji", &t)
                            .size(px(MESSAGE_ROW))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let target = this.writing_target();
                                this.open_emoji_picker(target, window, cx)
                            })),
                    )
                    .child(
                        icon_button("send", Icon::Send, "Send (Enter)", &t)
                            .size(px(MESSAGE_ROW))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
            .child(
                div()
                    .pt(Theme::space(1))
                    .text_size(px(t.size.caption))
                    .when(self.composer_error.is_some(), |d| {
                        d.font_weight(FontWeight::MEDIUM)
                    })
                    .child(hint),
            )
    }
}
