//! Composer: validates locally, queues text through client-core or sends a draft with
//! files or a GIF at once, shows errors and delivery hints. Delivery state of sent
//! messages is shown on the rows themselves.

use gpui::{
    App, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use yapp_client_core::cache::Timeline;
use yapp_client_core::composer::Suggesting;
use yapp_domain::{ChannelId, MessageBody, MessageId};

use std::path::PathBuf;
use std::time::Duration;

use crate::draft_gif::DraftGif;
use crate::icons::Icon;
use crate::message_list::PENDING_GRACE_MS;
use crate::replies::ReplyTarget;
use crate::shell::Shell;
use crate::text_input::{MESSAGE_ROW, TextInput};
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;

/// How to use the composer, shown under it. Pasting covers images copied from
/// anywhere, including a browser, which can't drag them in yet.
const HINT: &str = if cfg!(target_os = "macos") {
    "Enter to send · ↑ to edit your last message · ⌘V or drop to attach images and files"
} else {
    "Enter to send · ↑ to edit your last message · Ctrl+V or drop to attach images and files"
};

/// Where you write and read: the open channel, or the thread open beside it. Names a
/// composer, and the list of messages above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposeTarget {
    /// The open channel's, under its messages.
    Channel,
    /// The open thread's (ADR-0015).
    Thread,
}

/// What one composer holds besides its text: the message it answers and the
/// suggestions for what's being typed. Each composer has its own, so the same code
/// serves them all.
pub(crate) struct ComposerState {
    pub(crate) input: Entity<TextInput>,
    /// The message its next send answers.
    pub(crate) replying_to: Option<ReplyTarget>,
    /// The list open over it: people for `@name`, emoji for `:code`, commands for
    /// `/name` (#165's action engine). Set through [`ComposerState::show`].
    suggestions: Option<Suggesting>,
    /// The command picked from those suggestions: which app's, since two may share a name.
    pub(crate) picked_command: Option<yapp_client_core::commands::PickedCommand>,
    /// A draft just put in it, so its change isn't taken for typing.
    pub(crate) restored_draft: Option<String>,
    /// Saves its draft after a pause in typing.
    pub(crate) draft_save: Option<Task<()>>,
}

impl ComposerState {
    pub(crate) fn new(input: Entity<TextInput>) -> ComposerState {
        ComposerState {
            input,
            replying_to: None,
            suggestions: None,
            picked_command: None,
            restored_draft: None,
            draft_save: None,
        }
    }

    /// Whether it shows suggestions (names, emoji or commands).
    pub(crate) fn suggesting(&self) -> bool {
        self.suggestions.is_some()
    }

    /// The list open over it, if any.
    pub(crate) fn suggestions(&self) -> Option<&Suggesting> {
        self.suggestions.as_ref()
    }

    pub(crate) fn suggestions_mut(&mut self) -> Option<&mut Suggesting> {
        self.suggestions.as_mut()
    }

    /// The open list, taken out (to update it).
    pub(crate) fn take_suggestions(&mut self) -> Option<Suggesting> {
        self.suggestions.take()
    }

    /// Show `list` over it (or none): while one is open, the input's ↑ ↓ Home End and
    /// Enter move in it.
    pub(crate) fn show(&mut self, list: Option<Suggesting>, cx: &mut App) {
        let open = list.is_some();
        self.suggestions = list;
        self.input.update(cx, |input, _| input.set_list_open(open));
    }

    /// Drop its suggestions.
    pub(crate) fn stop_suggesting(&mut self, cx: &mut App) {
        self.show(None, cx);
    }
}

/// How the composer's draft goes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sending {
    /// There's nothing to send.
    Nothing,
    /// Text alone: queued, so it goes even while offline.
    Queued,
    /// With files or a GIF: they need a connection (files are uploaded, a GIF is looked
    /// up by the server), so the draft stays until it's sent.
    Now,
}

/// How a draft of `text`, `files` and maybe a GIF goes out.
pub(crate) fn sending(text: &str, files: usize, gif: bool) -> Sending {
    match (files > 0 || gif, text.trim().is_empty()) {
        (true, _) => Sending::Now,
        (false, true) => Sending::Nothing,
        (false, false) => Sending::Queued,
    }
}

impl Shell {
    /// The composer `target` names, if it's there.
    pub(crate) fn composer(&self, target: ComposeTarget) -> Option<&ComposerState> {
        match target {
            ComposeTarget::Channel => Some(&self.composer),
            ComposeTarget::Thread => self.thread.as_ref().map(|t| &t.composer),
        }
    }

    pub(crate) fn composer_mut(&mut self, target: ComposeTarget) -> Option<&mut ComposerState> {
        match target {
            ComposeTarget::Channel => Some(&mut self.composer),
            ComposeTarget::Thread => self.thread.as_mut().map(|t| &mut t.composer),
        }
    }

    /// The timeline `target`'s composer writes in, if it's open.
    pub(crate) fn timeline_of(&self, target: ComposeTarget) -> Option<Timeline> {
        match target {
            ComposeTarget::Channel => self.channel.map(Timeline::Channel),
            ComposeTarget::Thread => self.thread.as_ref().map(|t| Timeline::Thread {
                channel: t.channel,
                root: t.root,
            }),
        }
    }

    /// The composer you're writing in: the one focused last.
    pub(crate) fn writing_in(&self) -> ComposeTarget {
        self.writing_in
    }

    /// Put the caret in `target`'s composer.
    pub(crate) fn focus_composer_of(
        &self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(composer) = self.composer(target) {
            window.focus(&composer.input.focus_handle(cx), cx);
        }
    }

    pub(crate) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let draft = self.composer.input.read(cx).text().to_string();
        let Some(text) = self.command_or_message(channel, &draft, window, cx) else {
            return;
        };
        let gif = self.draft_gifs.get(channel).cloned();
        match sending(&text, self.pending_files.len(), gif.is_some()) {
            Sending::Nothing => {}
            Sending::Queued => self.queue_text(channel, text, window, cx),
            Sending::Now => {
                // Check the text first, so a bad draft costs no upload.
                if let Err(e) = MessageBody::parse_optional(&text) {
                    self.show_problem(format!("Can't send: {e}"));
                    cx.notify();
                    return;
                }
                self.send_now(channel, text, gif, window, cx);
            }
        }
    }

    /// Text alone: into the outbox, and the composer empties at once.
    fn queue_text(
        &mut self,
        channel: ChannelId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Validate before clearing, so a rejected draft stays editable.
        if let Err(e) = MessageBody::parse(&text) {
            self.show_problem(format!("Can't send: {e}"));
            cx.notify();
            return;
        }
        self.drop_problem();
        self.composer.input.update(cx, |c, cx| c.clear(window, cx));
        let client = self.client.clone();
        let replying_to = self.composer.replying_to.take();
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
                let failed = match result {
                    Ok(Ok(_)) => false,
                    Ok(Err(e)) => {
                        s.show_failure(Some("Not queued"), &e, cx);
                        true
                    }
                    Err(e) => {
                        s.show_problem(format!("Not queued: {e}"));
                        true
                    }
                };
                if failed {
                    // Keep answering, unless another reply was begun or the channel
                    // changed meanwhile (a reply answers a message in its own channel).
                    if s.composer.replying_to.is_none() && s.channel == Some(channel) {
                        s.composer.replying_to = replying_to;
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

    /// With files or a GIF: upload the files, then send them with `text` and `gif` as
    /// one message. The whole draft (text, files, GIF and reply) stays until it's sent,
    /// so nothing is lost if this fails, offline included.
    fn send_now(
        &mut self,
        channel: ChannelId,
        text: String,
        gif: Option<DraftGif>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sending {
            return;
        }
        self.sending = true;
        self.drop_problem();
        let files: Vec<PathBuf> = self.pending_files.iter().map(|f| f.path.clone()).collect();
        let client = self.client.clone();
        let reply_to = self.composer.replying_to.as_ref().map(|r| r.id);
        let sent_gif = gif.clone();
        let job = self.rt.spawn(async move {
            let mut uploaded = Vec::with_capacity(files.len());
            for file in &files {
                uploaded.push(client.upload_attachment(channel, file).await?);
            }
            match (gif, reply_to) {
                (Some(gif), _) => {
                    let message = gif.message(&text, uploaded, reply_to);
                    client.send_gif(channel, message).await
                }
                (None, Some(to)) => client
                    .send_reply(channel, to, &text, uploaded)
                    .await
                    .map(drop),
                (None, None) => client
                    .send_message_with(channel, &text, uploaded)
                    .await
                    .map(drop),
            }
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.sending = false;
                match result {
                    Ok(Ok(())) => s.clear_sent(channel, sent_gif, reply_to, window, cx),
                    Ok(Err(e)) => s.show_failure(Some("Not sent"), &e, cx),
                    Err(e) => s.show_problem(format!("Not sent: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The draft just sent from `channel` goes: its files, its GIF and the reply (each
    /// only if it's still the one sent), and its text.
    fn clear_sent(
        &mut self,
        channel: ChannelId,
        gif: Option<DraftGif>,
        reply_to: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_files.clear();
        if gif.is_some() && self.draft_gifs.get(channel) == gif.as_ref() {
            self.draft_gifs.take(channel);
        }
        if self.composer.replying_to.as_ref().map(|r| r.id) == reply_to {
            self.composer.replying_to = None;
        }
        if self.channel == Some(channel) {
            self.composer.input.update(cx, |c, cx| c.clear(window, cx));
        } else {
            // Sent after you moved on: what was saved as its draft has gone out.
            self.forget_draft(channel);
        }
    }

    pub(crate) fn render_composer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let focused = self.composer.input.focus_handle(cx).is_focused(window);
        let hint = match (self.render_composer_notice(cx), self.typing_line()) {
            (Some(notice), _) => notice,
            (None, typing) => match (self.render_command_state(), typing) {
                (Some(command), _) => command,
                (None, Some(typing)) => div().text_color(c.text).child(typing).into_any_element(),
                (None, None) => div().text_color(c.muted).child(HINT).into_any_element(),
            },
        };
        div()
            .flex_none()
            .px(Theme::space(4))
            .pb(Theme::space(3))
            .children(self.render_answer_cards(cx))
            .children(self.render_draft_gif(cx))
            .when(!self.pending_files.is_empty(), |d| {
                d.child(self.render_pending_files(cx))
            })
            .children(self.render_reply_bar(ComposeTarget::Channel, cx))
            .children(self.render_suggestions(ComposeTarget::Channel, cx))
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
                    .bg(c.bg)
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
                    .child(div().flex_1().min_w_0().child(self.composer.input.clone()))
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
                    .child(hint),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_alone_is_queued_and_files_or_a_gif_go_at_once() {
        assert_eq!(sending("", 0, false), Sending::Nothing);
        assert_eq!(sending(" \n ", 0, false), Sending::Nothing);
        assert_eq!(sending("hi", 0, false), Sending::Queued);
        assert_eq!(sending("", 1, false), Sending::Now);
        assert_eq!(sending("", 0, true), Sending::Now, "a GIF on its own");
        assert_eq!(sending("look", 0, true), Sending::Now, "a GIF with text");
        assert_eq!(sending("look", 2, true), Sending::Now);
    }
}
