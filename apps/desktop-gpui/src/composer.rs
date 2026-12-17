//! Composer: validates locally, queues text through client-core or sends a draft with
//! files or a GIF at once, shows errors and delivery hints. Its state is client-core's
//! composer model (#165); its look is C2: a slim line at rest, a framed draft with a
//! footer of working keys while you write. Delivery state of sent messages is shown on
//! the rows themselves.

use gpui::{
    App, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use yapp_client_core::SendOptions;
use yapp_client_core::cache::Timeline;
use yapp_client_core::composer::{Chip, ChipMessage, Composer, Suggesting};
use yapp_client_core::gifs::GifMessage;
use yapp_domain::{ChannelId, MessageBody, MessageId};

use std::path::PathBuf;
use std::time::Duration;

use crate::draft_gif::DraftGif;
use crate::icons::{Icon, icon};
use crate::message_list::PENDING_GRACE_MS;
use crate::shell::Shell;
use crate::text_input::{MESSAGE_ROW, TextInput};
use crate::theme::Theme;
use crate::ui::shortcut;

/// Where you write and read: the open channel, or the thread open beside it. Names a
/// composer, and the list of messages above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposeTarget {
    /// The open channel's, under its messages.
    Channel,
    /// The open thread's (ADR-0015).
    Thread,
}

/// One composer: its input, and the draft it writes (#165's model: the text, the
/// message it answers, its files and the suggestion list open over it). Each composer
/// has its own, so the same code serves them all.
pub(crate) struct ComposerState {
    pub(crate) input: Entity<TextInput>,
    /// The draft. Its list is set through [`ComposerState::show`], so the input knows.
    model: Composer,
    /// The command picked from those suggestions: which app's, since two may share a name.
    pub(crate) picked_command: Option<yapp_client_core::commands::PickedCommand>,
    /// A draft just put in it, so its change isn't taken for typing.
    pub(crate) restored_draft: Option<String>,
    /// Saves its draft after a pause in typing.
    pub(crate) draft_save: Option<Task<()>>,
    /// What its open argument form does when sent.
    pub(crate) form_for: crate::command_form::FormFor,
    /// Its form was sent and the server hasn't answered yet.
    pub(crate) form_busy: bool,
    /// What was typed before an edit form opened over it: it comes back when the form
    /// closes.
    pub(crate) form_stash: Option<String>,
}

impl ComposerState {
    pub(crate) fn new(input: Entity<TextInput>) -> ComposerState {
        ComposerState {
            input,
            model: Composer::default(),
            picked_command: None,
            restored_draft: None,
            draft_save: None,
            form_for: Default::default(),
            form_busy: false,
            form_stash: None,
        }
    }

    pub(crate) fn model(&self) -> &Composer {
        &self.model
    }

    /// The draft, to change its chip or files. Its list goes through [`Self::show`].
    pub(crate) fn model_mut(&mut self) -> &mut Composer {
        &mut self.model
    }

    /// The message its next send answers.
    pub(crate) fn replying_to(&self) -> Option<&ChipMessage> {
        match self.model.chip()? {
            Chip::Reply(message) => Some(message),
            Chip::Edit(_) => None,
        }
    }

    /// Answer `message` with the next send.
    pub(crate) fn reply_to(&mut self, message: ChipMessage) {
        self.model.set_chip(Some(Chip::Reply(message)));
    }

    /// The reply, taken off the draft (it's being sent, or cancelled).
    pub(crate) fn take_reply(&mut self) -> Option<ChipMessage> {
        self.replying_to()?;
        match self.model.take_chip() {
            Some(Chip::Reply(message)) => Some(message),
            _ => None,
        }
    }

    /// A send failed: answer `message` again, unless another reply was begun meanwhile.
    pub(crate) fn reply_again(&mut self, message: Option<ChipMessage>) {
        if self.model.chip().is_none() {
            self.model.set_chip(message.map(Chip::Reply));
        }
    }

    /// Whether it shows suggestions (names, emoji or commands).
    pub(crate) fn suggesting(&self) -> bool {
        self.model.suggesting().is_some()
    }

    /// The list open over it, if any.
    pub(crate) fn suggestions(&self) -> Option<&Suggesting> {
        self.model.suggesting()
    }

    pub(crate) fn suggestions_mut(&mut self) -> Option<&mut Suggesting> {
        self.model.suggesting_mut()
    }

    /// The draft, taken out to change it where `self` can't be borrowed; give it back
    /// with [`Self::put_model`].
    pub(crate) fn take_model(&mut self) -> Composer {
        std::mem::take(&mut self.model)
    }

    pub(crate) fn put_model(&mut self, model: Composer, cx: &mut App) {
        self.model = model;
        self.sync_list_open(cx);
    }

    /// Show `list` over it (or none): while one is open, the input's ↑ ↓ Home End and
    /// Enter move in it.
    pub(crate) fn show(&mut self, list: Option<Suggesting>, cx: &mut App) {
        match list {
            Some(list) => self.model.choose(list),
            None => self.model.close_list(),
        }
        self.sync_list_open(cx);
    }

    fn sync_list_open(&self, cx: &mut App) {
        let open = self.model.suggesting().is_some();
        self.input.update(cx, |input, _| input.set_list_open(open));
    }

    /// Drop its suggestions.
    pub(crate) fn stop_suggesting(&mut self, cx: &mut App) {
        self.show(None, cx);
    }
}

/// What a send with files took from the draft, to clear once it's sent.
struct Sent {
    files: Vec<PathBuf>,
    gif: Option<DraftGif>,
    reply_to: Option<MessageId>,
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
        self.submit_as(false, window, cx)
    }

    /// [`Self::submit`], without notifying anyone when `silent` (#165).
    pub(crate) fn submit_as(&mut self, silent: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        if self.composer.model().form().is_some() {
            return self.submit_form(ComposeTarget::Channel, window, cx);
        }
        let draft = self.composer.input.read(cx).text().to_string();
        let Some(text) = self.command_or_message(ComposeTarget::Channel, &draft, window, cx) else {
            return;
        };
        let gif = self.draft_gifs.get(channel).cloned();
        let files = self.composer.model().attachments().len();
        match sending(&text, files, gif.is_some()) {
            // Asked for by name (Send silently), so say why nothing happened.
            Sending::Nothing if silent => {
                self.show_problem("Write a message first, then send it silently");
                cx.notify();
            }
            Sending::Nothing => {}
            Sending::Queued => self.queue_text(channel, text, silent, window, cx),
            Sending::Now => {
                // Check the text first, so a bad draft costs no upload.
                if let Err(e) = MessageBody::parse_optional(&text) {
                    self.show_problem(format!("Can't send: {e}"));
                    cx.notify();
                    return;
                }
                // A file the server is known to refuse: said before any upload starts.
                if let Some(why) = self.draft_too_large() {
                    self.show_problem(format!("Not sent: {why}"));
                    cx.notify();
                    return;
                }
                self.send_now(channel, text, gif, silent, window, cx);
            }
        }
    }

    /// Text alone: into the outbox, and the composer empties at once.
    fn queue_text(
        &mut self,
        channel: ChannelId,
        text: String,
        silent: bool,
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
        let replying_to = self.composer.take_reply();
        let reply_to = replying_to.as_ref().map(|r| r.id);
        let options = SendOptions {
            reply_to,
            thread_root: None,
            silent,
        };
        let job = self
            .rt
            .spawn(async move { client.send_with(channel, &text, Vec::new(), options).await });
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
                    if s.channel == Some(channel) {
                        s.composer.reply_again(replying_to);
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
        silent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sending {
            return;
        }
        self.sending = true;
        self.drop_problem();
        let files: Vec<PathBuf> = (self.composer.model().attachments().iter())
            .map(|f| f.path.clone())
            .collect();
        let sent_files = files.clone();
        let client = self.client.clone();
        let reply_to = self.composer.replying_to().map(|r| r.id);
        let sent_gif = gif.clone();
        let job = self.rt.spawn(async move {
            let mut uploaded = Vec::with_capacity(files.len());
            for file in &files {
                uploaded.push(client.upload_attachment(channel, file).await?);
            }
            match gif {
                Some(gif) => {
                    let message = GifMessage {
                        silent,
                        ..gif.message(&text, uploaded, reply_to)
                    };
                    client.send_gif(channel, message).await
                }
                None => {
                    let options = SendOptions {
                        reply_to,
                        thread_root: None,
                        silent,
                    };
                    let sent = client.send_with(channel, &text, uploaded, options).await;
                    sent.map(drop)
                }
            }
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.sending = false;
                match result {
                    Ok(Ok(())) => {
                        let sent = Sent {
                            files: sent_files,
                            gif: sent_gif,
                            reply_to,
                        };
                        s.clear_sent(channel, sent, window, cx)
                    }
                    Ok(Err(e)) => s.show_failure(Some("Not sent"), &e, cx),
                    Err(e) => s.show_problem(format!("Not sent: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The draft just sent from `channel` goes: its files, its GIF and the reply (each
    /// only if it's still the one sent), and its text. Here, or in the draft kept for
    /// `channel` if you moved on meanwhile.
    fn clear_sent(
        &mut self,
        channel: ChannelId,
        sent: Sent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Sent {
            files,
            gif,
            reply_to,
        } = sent;
        if gif.is_some() && self.draft_gifs.get(channel) == gif.as_ref() {
            self.draft_gifs.take(channel);
        }
        self.forget_pasted(&files);
        if self.channel == Some(channel) {
            let composer = &mut self.composer;
            composer.model_mut().forget_files(&files);
            if reply_to.is_some() && composer.replying_to().map(|r| r.id) == reply_to {
                composer.take_reply();
            }
            composer.input.update(cx, |c, cx| c.clear(window, cx));
        } else {
            let timeline = Timeline::Channel(channel);
            self.parked_drafts.forget_files(timeline, &files);
            let parked = self
                .parked_drafts
                .get(timeline)
                .and_then(|d| d.chip.as_ref());
            if reply_to.is_some() && parked.map(|c| c.message().id) == reply_to {
                self.parked_drafts.forget_chip(timeline);
            }
            // Its text was saved as its draft: it has gone out.
            self.forget_draft(channel);
        }
    }

    /// The channel's composer (C2): at rest one slim line (⌘J, the placeholder,
    /// "Scheduled (n)" while you have some, a quiet hint); while you write, a frame with a focus ring holding the reply line, the text,
    /// the files and a footer of keys that work here, "Draft saved" and Send. The ⌘J
    /// palette opens above it.
    pub(crate) fn render_composer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let focused = self.composer.input.focus_handle(cx).is_focused(window);
        let model = self.composer.model();
        let writing = Open {
            focused,
            palette: self.actions.is_some(),
            send_menu: self.send_menu.is_open(),
            text: !self.composer.input.read(cx).text().is_empty(),
            extras: model.chip().is_some()
                || model.form().is_some()
                || !model.attachments().is_empty(),
        }
        .opened();
        let status = match (self.render_composer_notice(cx), self.typing_line()) {
            (Some(notice), _) => Some(notice),
            (None, typing) => match (self.render_command_state(), typing) {
                (Some(command), _) => Some(command),
                (None, Some(typing)) => {
                    Some(div().text_color(c.text).child(typing).into_any_element())
                }
                (None, None) => None,
            },
        };
        let frame = frame(&t, focused)
            .id("composer")
            .role(Role::Group)
            .aria_label("Message composer");
        let frame = if writing {
            frame
                .children(self.render_reply_bar(ComposeTarget::Channel, cx))
                .child(match self.render_form(ComposeTarget::Channel, cx) {
                    Some(form) => form,
                    None => div()
                        .px(Theme::space(3))
                        .py(px(10.0))
                        .line_height(px(MESSAGE_ROW))
                        .child(self.composer.input.clone())
                        .into_any_element(),
                })
                .when(!model.attachments().is_empty(), |d| {
                    d.child(self.render_pending_files(cx))
                })
                .when(model.form().is_none(), |d| {
                    d.child(self.render_composer_footer(cx))
                })
        } else {
            frame
                .h(px(44.0))
                .pl(px(6.0))
                .pr(px(10.0))
                .flex_row()
                .items_center()
                .gap(Theme::space(2))
                .child(actions_button(&t, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(MESSAGE_ROW))
                        .child(self.composer.input.clone()),
                )
                // Your scheduled messages stay one click away while the box rests.
                .children(self.render_scheduled_pill(cx))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(format!("/ commands · {} actions", shortcut::label("mod-j"))),
                )
        };
        div()
            .flex_none()
            .px(Theme::space(4))
            .pb(Theme::space(3))
            .children(self.render_answer_cards(cx))
            .children(self.render_draft_gif(cx))
            .children(self.render_suggestions(ComposeTarget::Channel, cx))
            .children(self.render_sticker_suggestions(cx))
            .child(
                div()
                    .relative()
                    .children(self.render_actions(ComposeTarget::Channel, cx))
                    .child(frame),
            )
            .children(status.map(|status| {
                div()
                    .pt(Theme::space(1))
                    .text_size(px(t.size.caption))
                    .child(status)
            }))
    }

    /// Under the text: the keys that work here, "Draft saved" once the draft is kept,
    /// and Send.
    fn render_composer_footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let saved = self
            .timeline_of(ComposeTarget::Channel)
            .is_some_and(|timeline| {
                let text = self.composer.input.read(cx).text();
                !text.is_empty() && self.drafts.is_saved(timeline, text)
            });
        let hint = |id: &'static str, keys: &str, what: &str| {
            div()
                .id(id)
                .role(Role::Button)
                .flex()
                .gap(Theme::space(1))
                .cursor_pointer()
                .hover(|s| s.text_color(c.soft))
                .child(div().text_color(c.soft).child(shortcut::label(keys)))
                .child(what.to_owned())
        };
        div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .pl(Theme::space(3))
            .pr(Theme::space(2))
            .py(px(7.0))
            .border_t_1()
            .border_color(c.line)
            .text_size(px(t.size.caption))
            .text_color(c.muted)
            .child(
                hint("composer-actions", "mod-j", "actions")
                    .aria_label("Actions")
                    .on_click(cx.listener(|this, click, window, cx| {
                        this.actions_button(click, window, cx)
                    })),
            )
            .child(
                hint("composer-attach", "mod-u", "attach")
                    .aria_label("Attach files")
                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
            )
            .child(
                div()
                    .flex()
                    .gap(Theme::space(1))
                    .child(
                        div()
                            .text_color(c.soft)
                            .child(shortcut::label("shift-enter")),
                    )
                    .child("new line"),
            )
            .child(div().flex_1())
            .when(saved, |d| d.child("Draft saved"))
            .children(self.render_scheduled_pill(cx))
            .child(self.render_send_split(cx))
    }
}

/// What keeps the channel's composer open rather than resting as one slim line.
#[derive(Debug, Default, Clone, Copy)]
struct Open {
    /// The caret is in it.
    focused: bool,
    /// The ⌘J palette is open over it.
    palette: bool,
    /// Its Send menu is open: the menu hangs off the footer, so the footer must show.
    send_menu: bool,
    /// There's text in it.
    text: bool,
    /// A reply line, a command form or files.
    extras: bool,
}

impl Open {
    fn opened(self) -> bool {
        self.focused || self.palette || self.send_menu || self.text || self.extras
    }
}

/// The composer's frame: the panel, a hairline, and while focused the accent ring with
/// its glow.
pub(crate) fn frame(t: &Theme, focused: bool) -> gpui::Div {
    let c = t.colors;
    div()
        .flex()
        .flex_col()
        .rounded(px(t.radius.lg))
        .border_1()
        .bg(c.panel)
        .text_size(px(t.size.body))
        .map(|d| match focused {
            true => d.border_color(c.focus_ring).shadow(vec![gpui::BoxShadow {
                color: c.focus_glow,
                offset: gpui::point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(3.0),
                inset: false,
            }]),
            false => d.border_color(c.line),
        })
}

/// The ⌘J button at the start of the composer at rest: the actions palette.
fn actions_button(t: &Theme, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let c = t.colors;
    div()
        .id("composer-actions-button")
        .role(Role::Button)
        .aria_label("Actions")
        .flex_none()
        .h(px(30.0))
        .px(Theme::space(2))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(7.0))
        .bg(c.hover)
        .text_color(c.soft)
        .text_size(px(t.size.caption))
        .cursor_pointer()
        .hover(|s| s.bg(c.selected))
        .child(icon(Icon::Actions, 14.0, c.accent))
        .child(shortcut::label("mod-j"))
        .on_click(cx.listener(|this, click, window, cx| this.actions_button(click, window, cx)))
}

/// Send, with its key.
pub(crate) fn send_button(t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id("send")
        .role(Role::Button)
        .aria_label("Send")
        .flex_none()
        .h(px(28.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(t.radius.sm))
        .bg(c.accent_strong)
        .text_color(c.on_strong)
        .text_size(px(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .child("Send")
        .child(
            div()
                .text_size(px(t.size.caption - 0.5))
                .opacity(0.75)
                .child(shortcut::label("enter")),
        )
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

    fn resting() -> Open {
        Open::default()
    }

    #[test]
    fn an_empty_unfocused_composer_rests_as_one_line() {
        assert!(!resting().opened());
    }

    #[test]
    fn focus_text_files_or_a_palette_open_it() {
        for open in [
            Open {
                focused: true,
                ..resting()
            },
            Open {
                palette: true,
                ..resting()
            },
            Open {
                text: true,
                ..resting()
            },
            Open {
                extras: true,
                ..resting()
            },
        ] {
            assert!(open.opened(), "{open:?}");
        }
    }

    /// ⌘J → Send later on an empty draft: the Send menu takes the keys, so the box isn't
    /// focused, yet the menu hangs off its footer. Resting would hide it (seen 2026-12-17).
    #[test]
    fn an_open_send_menu_keeps_it_open_so_the_menu_shows() {
        assert!(
            Open {
                send_menu: true,
                ..resting()
            }
            .opened()
        );
    }
}
