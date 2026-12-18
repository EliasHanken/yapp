//! Composer: validates locally, queues text through client-core or sends a draft with
//! files or a GIF at once, shows errors and delivery hints. Its state is client-core's
//! composer model (#165); its look is "Composer, ours" (M3 slice 11): a raised surface
//! with a hairline that brightens while you write, no coloured ring. At rest one line;
//! while you write, the reply line, the text, the files and one row of tools
//! (`composer_tools.rs`), or a command's chip and who answers it (`command_chip.rs`).
//! Delivery state of sent messages is shown on the rows themselves.

use gpui::{
    AnyElement, App, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use yapp_client_core::SendOptions;
use yapp_client_core::cache::Timeline;
use yapp_client_core::commands::{OptionForm, PickedCommand, command_text};
use yapp_client_core::composer::{Chip, ChipMessage, Composer, Suggesting};
use yapp_domain::{InstallationId, MessageBody, MessageId};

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
    /// Its command, when its name became a chip, is which one exactly (two apps may
    /// share a name): set through [`ComposerState::use_command`].
    model: Composer,
    /// Enter was pressed on a `/name` nothing here has: the line saying so shows even
    /// while the name is still being typed. Gone with the next change.
    pub(crate) typo_asked: bool,
    /// The + menu opened `/` for this app: only its commands are suggested, while the
    /// draft is a `/name` being typed.
    pub(crate) only_app: Option<InstallationId>,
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
    /// The chip's command's options as pills, when it has options (M3 slice 11): the
    /// input holds the focused pill's value.
    pub(crate) options: Option<OptionForm>,
}

impl ComposerState {
    pub(crate) fn new(input: Entity<TextInput>) -> ComposerState {
        ComposerState {
            input,
            model: Composer::default(),
            typo_asked: false,
            only_app: None,
            restored_draft: None,
            draft_save: None,
            form_for: Default::default(),
            form_busy: false,
            form_stash: None,
            options: None,
        }
    }

    pub(crate) fn model(&self) -> &Composer {
        &self.model
    }

    /// The draft, to change its chip or files. Its list goes through [`Self::show`].
    pub(crate) fn model_mut(&mut self) -> &mut Composer {
        &mut self.model
    }

    /// The command the draft uses, if its name is a chip.
    pub(crate) fn command(&self) -> Option<&PickedCommand> {
        self.model.command()
    }

    /// The draft as it's sent and kept: with a command, its `/name` before the text.
    pub(crate) fn draft_text(&self, cx: &App) -> String {
        let text = self.input.read(cx).text();
        match (self.model.command(), &self.options) {
            (Some(command), Some(form)) => command_text(&command.name, &form.draft_line()),
            (Some(command), None) => command_text(&command.name, text),
            (None, _) => text.to_owned(),
        }
    }

    /// Whether there's nothing in it to send or keep: no text, no command.
    pub(crate) fn is_blank(&self, cx: &App) -> bool {
        self.model.command().is_none() && self.input.read(cx).text().is_empty()
    }

    /// Use `command`, its name a chip before the text, which becomes `args`. ⌫ at the
    /// text's start then turns the chip back into text.
    pub(crate) fn use_command(&mut self, command: PickedCommand, args: &str, cx: &mut App) {
        self.only_app = None;
        // Another command's pills don't carry over; the new one's are built after.
        self.options = None;
        self.model.set_command(Some(command));
        self.sync_list_open(cx);
        let args = args.to_owned();
        self.input.update(cx, |input, cx| {
            input.set_reports_start(true);
            input.set_text(args, cx);
        });
    }

    /// The command is gone (sent, cancelled, back to text): the input is plain again.
    pub(crate) fn drop_command(&mut self, cx: &mut App) {
        self.model.set_command(None);
        self.options = None;
        self.sync_list_open(cx);
        self.input.update(cx, |input, cx| {
            input.set_reports_start(false);
            input.set_ghost(None, cx);
        });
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

    pub(crate) fn sync_list_open(&self, cx: &mut App) {
        // Pills take ↑ ↓ and Enter too, for their lists.
        let open = self.model.suggesting().is_some() || self.options.is_some();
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

    /// Whether a draft with files or a GIF is on its way from `target`'s composer.
    pub(crate) fn is_sending(&self, target: ComposeTarget) -> bool {
        self.timeline_of(target)
            .is_some_and(|timeline| self.sending.contains(&timeline))
    }

    /// The composer showing `timeline`'s draft now, if one does.
    pub(crate) fn composer_showing(&self, timeline: Timeline) -> Option<ComposeTarget> {
        let of = |target| self.timeline_of(target);
        showing(
            timeline,
            of(ComposeTarget::Channel),
            of(ComposeTarget::Thread),
        )
    }

    pub(crate) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_in(ComposeTarget::Channel, false, window, cx)
    }

    /// [`Self::submit`], without notifying anyone when `silent` (#165).
    pub(crate) fn submit_as(&mut self, silent: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_in(ComposeTarget::Channel, silent, window, cx)
    }

    /// Send `target`'s draft where it writes (the channel, or the thread): text alone is
    /// queued; with files or a GIF it goes at once.
    pub(crate) fn submit_in(
        &mut self,
        target: ComposeTarget,
        silent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(timeline), Some(composer)) = (self.timeline_of(target), self.composer(target))
        else {
            return;
        };
        if composer.model().form().is_some() {
            return self.submit_form(target, window, cx);
        }
        let draft = composer.draft_text(cx);
        let Some(text) = self.command_or_message(target, &draft, window, cx) else {
            return;
        };
        let gif = self.draft_gifs.get(timeline).cloned();
        let files = self
            .composer(target)
            .map_or(0, |c| c.model().attachments().len());
        match sending(&text, files, gif.is_some()) {
            // Asked for by name (Send silently), so say why nothing happened.
            Sending::Nothing if silent => {
                self.show_problem_in(target, "Write a message first, then send it silently");
                cx.notify();
            }
            Sending::Nothing => {}
            Sending::Queued => self.queue_text(target, timeline, text, silent, window, cx),
            Sending::Now => {
                // Check the text first, so a bad draft costs no upload.
                if let Err(e) = MessageBody::parse_optional(&text) {
                    self.show_problem_in(target, format!("Can't send: {e}"));
                    cx.notify();
                    return;
                }
                // A file the server is known to refuse: said before any upload starts.
                if let Some(why) = self.draft_too_large(target) {
                    self.show_problem_in(target, format!("Not sent: {why}"));
                    cx.notify();
                    return;
                }
                self.send_now(target, timeline, text, gif, silent, window, cx);
            }
        }
    }

    /// Text alone: into the outbox, and the composer empties at once.
    fn queue_text(
        &mut self,
        target: ComposeTarget,
        timeline: Timeline,
        text: String,
        silent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Validate before clearing, so a rejected draft stays editable.
        if let Err(e) = MessageBody::parse(&text) {
            self.show_problem_in(target, format!("Can't send: {e}"));
            cx.notify();
            return;
        }
        self.drop_problem_in(target);
        let also_in_channel = self.also_send_wanted(target);
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.input.update(cx, |c, cx| c.clear(window, cx));
        let replying_to = composer.take_reply();
        let options = SendOptions {
            reply_to: replying_to.as_ref().map(|r| r.id),
            thread_root: timeline.thread_root(),
            also_in_channel,
            silent,
        };
        let client = self.client.clone();
        let channel = timeline.channel();
        let job = self
            .rt
            .spawn(async move { client.send_with(channel, &text, Vec::new(), options).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                let at = notice_line(s.composer_showing(timeline));
                match result {
                    Ok(Ok(_)) => return s.also_send_done(timeline),
                    Ok(Err(e)) => s.show_failure_in(at, "Not queued", &e, cx),
                    Err(e) => s.show_problem_in(at, format!("Not queued: {e}")),
                }
                // Keep answering, unless another reply was begun or the composer moved
                // on meanwhile (a reply answers a message in its own timeline).
                if let Some(composer) = s.composer_showing(timeline).and_then(|t| s.composer_mut(t))
                {
                    composer.reply_again(replying_to);
                }
                cx.notify();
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
    #[allow(clippy::too_many_arguments)]
    fn send_now(
        &mut self,
        target: ComposeTarget,
        timeline: Timeline,
        text: String,
        gif: Option<DraftGif>,
        silent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self.composer(target) else {
            return;
        };
        if self.sending.contains(&timeline) {
            return;
        }
        let files: Vec<PathBuf> = (composer.model().attachments().iter())
            .map(|f| f.path.clone())
            .collect();
        let reply_to = composer.replying_to().map(|r| r.id);
        self.sending.insert(timeline);
        self.drop_problem_in(target);
        let sent_files = files.clone();
        let client = self.client.clone();
        let channel = timeline.channel();
        let options = SendOptions {
            reply_to,
            thread_root: timeline.thread_root(),
            also_in_channel: self.also_send_wanted(target),
            silent,
        };
        let sent_gif = gif.clone();
        let job = self.rt.spawn(async move {
            let mut uploaded = Vec::with_capacity(files.len());
            for file in &files {
                uploaded.push(client.upload_attachment(channel, file).await?);
            }
            match gif {
                Some(gif) => {
                    let message = gif.message(&text, uploaded, options);
                    client.send_gif(channel, message).await
                }
                None => {
                    let sent = client.send_with(channel, &text, uploaded, options).await;
                    sent.map(drop)
                }
            }
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.sending.remove(&timeline);
                // Said where it was sent from if that's still open, else in the channel.
                let at = notice_line(s.composer_showing(timeline));
                match result {
                    Ok(Ok(())) => {
                        let sent = Sent {
                            files: sent_files,
                            gif: sent_gif,
                            reply_to,
                        };
                        s.clear_sent(timeline, sent, window, cx)
                    }
                    Ok(Err(e)) => s.show_failure_in(at, "Not sent", &e, cx),
                    Err(e) => s.show_problem_in(at, format!("Not sent: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The draft just sent from `timeline` goes: its files, its GIF and the reply (each
    /// only if it's still the one sent), and its text. In the composer showing it, or in
    /// the draft kept for it if you moved on meanwhile.
    fn clear_sent(
        &mut self,
        timeline: Timeline,
        sent: Sent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Sent {
            files,
            gif,
            reply_to,
        } = sent;
        self.also_send_done(timeline);
        if gif.is_some() && self.draft_gifs.get(timeline) == gif.as_ref() {
            self.draft_gifs.take(timeline);
        }
        self.forget_pasted(&files);
        match self
            .composer_showing(timeline)
            .and_then(|t| self.composer_mut(t))
        {
            Some(composer) => {
                composer.model_mut().forget_files(&files);
                if reply_to.is_some() && composer.replying_to().map(|r| r.id) == reply_to {
                    composer.take_reply();
                }
                composer.input.update(cx, |c, cx| c.clear(window, cx));
            }
            None => {
                self.parked_drafts.forget_files(timeline, &files);
                let parked = self
                    .parked_drafts
                    .get(timeline)
                    .and_then(|d| d.chip.as_ref());
                if reply_to.is_some() && parked.map(|c| c.message().id) == reply_to {
                    self.parked_drafts.forget_chip(timeline);
                }
                // Its text was saved as its draft: it has gone out.
                self.forget_draft(timeline);
            }
        }
    }

    /// `target`'s composer, the channel's or the open thread's (one component, ADR-0015):
    /// at rest one line (⌘J, the placeholder and a faint "/ commands"; in the channel
    /// "Scheduled (n)" while you have some); while you write, the reply line, the text,
    /// the files and one row of tools, or a command's chip and who answers it. The ⌘J
    /// palette, the draft's GIF and the suggestion lists open above it.
    pub(crate) fn render_composer(
        &self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(composer) = self.composer(target) else {
            return div().into_any_element();
        };
        let t = self.theme;
        let c = t.colors;
        let in_channel = target == ComposeTarget::Channel;
        let focused = composer.input.focus_handle(cx).is_focused(window);
        let model = composer.model();
        let writing = self.composer_open(target, window, cx);
        #[cfg(test)]
        if target == ComposeTarget::Channel {
            self.forms_drawn.borrow_mut().push(writing);
        }
        let status = match target {
            ComposeTarget::Channel => self.render_channel_status(cx),
            ComposeTarget::Thread => self.render_thread_status(cx),
        };
        let (id, label) = match target {
            ComposeTarget::Channel => ("composer", "Message composer"),
            ComposeTarget::Thread => ("thread-composer", "Thread composer"),
        };
        let frame = frame(&t, focused)
            .id(id)
            .role(Role::Group)
            .aria_label(label);
        let frame = if writing {
            frame
                .children(self.render_reply_bar(target, cx))
                .child(match self.render_form(target, cx) {
                    Some(form) => form,
                    None => div()
                        .pt(px(13.0))
                        .pb(px(6.0))
                        .px(px(14.0))
                        .child(self.render_text_row(target, cx))
                        .into_any_element(),
                })
                .when(!model.attachments().is_empty(), |d| {
                    d.child(self.render_pending_files(target, cx))
                })
                .when(model.form().is_none(), |d| {
                    d.child(self.render_composer_strip(target, cx))
                })
        } else {
            frame
                .h(px(46.0))
                .pl(px(7.0))
                .pr(px(10.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(actions_button(&t, target, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(MESSAGE_ROW))
                        .child(composer.input.clone()),
                )
                // Your scheduled messages stay one click away while the box rests.
                .when(in_channel, |d| d.children(self.render_scheduled_pill(cx)))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(t.size.caption))
                        .text_color(c.faint)
                        .child("/ commands"),
                )
        };
        div()
            .flex_none()
            .px(Theme::space(4))
            .pb(Theme::space(3))
            .when(in_channel, |d| d.children(self.render_answer_cards(cx)))
            .children(self.render_draft_gif(target, cx))
            .children(self.render_suggestions(target, cx))
            .when(in_channel, |d| {
                d.children(self.render_sticker_suggestions(cx))
            })
            .child(
                div()
                    .relative()
                    .children(self.render_actions(target, cx))
                    .child(frame),
            )
            .children(status.map(|status| {
                div()
                    .pt(Theme::space(1))
                    .text_size(px(t.size.caption))
                    .child(status)
            }))
            .into_any_element()
    }

    /// The line under the channel's composer: what went wrong, else the command's
    /// state, else who's typing.
    fn render_channel_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.theme.colors;
        match (self.render_composer_notice(cx), self.typing_line()) {
            (Some(notice), _) => Some(notice),
            (None, typing) => match (self.render_command_state(), typing) {
                (Some(command), _) => Some(command),
                (None, Some(typing)) => {
                    Some(div().text_color(c.text).child(typing).into_any_element())
                }
                (None, None) => None,
            },
        }
    }

    /// The row at the foot of `target`'s open composer: what's wrong with a `/name`,
    /// else (in the channel) a command's "who answers" and Run, else the tools and Send.
    /// Whether `target`'s composer shows open (its text row and tools) rather than
    /// resting as one slim line, and why.
    fn composer_opens(&self, target: ComposeTarget, window: &Window, cx: &App) -> Open {
        let Some(composer) = self.composer(target) else {
            return Open::default();
        };
        let model = composer.model();
        Open {
            focused: composer.input.focus_handle(cx).is_focused(window),
            palette: self.actions.as_ref().is_some_and(|a| a.target == target),
            send_menu: (target == ComposeTarget::Channel && self.send_menu.is_open())
                || (self.tools_for == target
                    && (self.add_menu.is_open() || self.format_menu.is_open())),
            text: !composer.is_blank(cx),
            extras: model.chip().is_some()
                || model.form().is_some()
                || !model.attachments().is_empty(),
        }
    }

    pub(crate) fn composer_open(&self, target: ComposeTarget, window: &Window, cx: &App) -> bool {
        self.composer_opens(target, window, cx).opened()
    }

    fn render_composer_strip(&self, target: ComposeTarget, cx: &mut Context<Self>) -> AnyElement {
        if let Some(typo) = self.render_typo_line(target, cx) {
            return typo;
        }
        if target == ComposeTarget::Channel
            && let Some(strip) = self.render_command_strip(cx)
        {
            return strip;
        }
        self.render_tool_row(target, cx)
    }
}

/// What keeps the channel's composer open rather than resting as one slim line.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Open {
    /// The caret is in it.
    focused: bool,
    /// The ⌘J palette is open over it.
    palette: bool,
    /// One of its menus is open (Send ▾, +): a menu hangs off its tool row, so the row
    /// must show.
    send_menu: bool,
    /// There's text in it, or a command.
    text: bool,
    /// A reply line, a command form or files.
    extras: bool,
}

impl Open {
    fn opened(self) -> bool {
        self.focused || self.palette || self.send_menu || self.text || self.extras
    }
}

/// The composer's frame: a raised surface with 12 px corners and a hairline; while
/// you write in it the hairline brightens and a soft shadow lifts it. No coloured ring:
/// colour lives in the caret and Send.
pub(crate) fn frame(t: &Theme, focused: bool) -> gpui::Div {
    let c = t.colors;
    div()
        .flex()
        .flex_col()
        .rounded(px(t.radius.xl))
        .border_1()
        .bg(c.raised)
        .text_size(px(COMPOSER_TEXT))
        .map(|d| match focused {
            true => d.border_color(c.edge_focus).shadow(vec![gpui::BoxShadow {
                color: c.lift,
                offset: gpui::point(px(0.0), px(10.0)),
                blur_radius: px(28.0),
                spread_radius: px(0.0),
                inset: false,
            }]),
            false => d.border_color(c.edge),
        })
}

/// The size of what you write in the composer: a step up from the 13 px of the page,
/// so writing has room.
pub(crate) const COMPOSER_TEXT: f32 = 14.0;

/// The ⌘J button, at the start of `target`'s composer at rest and of its tool row: the
/// actions palette, for that composer.
pub(crate) fn actions_button(
    t: &Theme,
    target: ComposeTarget,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id("composer-actions-button")
        .role(Role::Button)
        .aria_label("Actions")
        .map(crate::ui::focus::reachable)
        .tooltip(crate::ui::tooltip::Tooltip::with_keys(
            "Actions",
            Some("mod-j"),
            *t,
        ))
        .flex_none()
        .h(px(28.0))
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
        .on_click(cx.listener(move |this, click, window, cx| {
            this.writing_in = target;
            this.actions_button(click, window, cx)
        }))
}

/// The labelled half of the split at the end of the tool row: `Send ↵`, or `Run ↵`
/// for a command.
pub(crate) fn send_button(label: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id("send")
        .role(Role::Button)
        .aria_label(label)
        .map(crate::ui::focus::reachable)
        .flex_none()
        .h(px(28.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(7.0))
        .bg(c.accent_strong)
        .text_color(c.on_strong)
        .text_size(px(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .child(label)
        .child(
            div()
                .text_size(px(t.size.caption - 0.5))
                .opacity(0.7)
                .child(shortcut::label("enter")),
        )
}

/// Which composer shows `timeline`, given what the channel's and the thread's show.
fn showing(
    timeline: Timeline,
    channel: Option<Timeline>,
    thread: Option<Timeline>,
) -> Option<ComposeTarget> {
    if channel == Some(timeline) {
        Some(ComposeTarget::Channel)
    } else if thread == Some(timeline) {
        Some(ComposeTarget::Thread)
    } else {
        None
    }
}

/// Where news of a send goes once it's done: the composer showing its timeline, or the
/// channel's line if none does, never a thread opened since.
fn notice_line(showing: Option<ComposeTarget>) -> ComposeTarget {
    showing.unwrap_or(ComposeTarget::Channel)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of #210: a send's failure from a thread that has closed (or given way to
    /// another thread) is said on the channel's line, never in another thread.
    #[test]
    fn news_of_a_send_goes_where_its_timeline_shows_or_the_channel() {
        let channel = yapp_domain::ChannelId::new();
        let thread = |root| Timeline::Thread { channel, root };
        let (a, b) = (thread(MessageId::new()), thread(MessageId::new()));
        let here = Timeline::Channel(channel);
        assert_eq!(showing(a, Some(here), Some(a)), Some(ComposeTarget::Thread));
        assert_eq!(
            showing(here, Some(here), Some(a)),
            Some(ComposeTarget::Channel)
        );
        assert_eq!(
            showing(a, Some(here), Some(b)),
            None,
            "another thread is open"
        );
        assert_eq!(
            notice_line(showing(a, Some(here), Some(b))),
            ComposeTarget::Channel
        );
        assert_eq!(
            notice_line(showing(a, Some(here), None)),
            ComposeTarget::Channel
        );
        assert_eq!(
            notice_line(showing(a, Some(here), Some(a))),
            ComposeTarget::Thread
        );
    }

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

    /// A shell on an offline cache that knows two channels with a few messages each.
    fn shell_with_two_channels(
        cx: &mut gpui::TestAppContext,
    ) -> (
        Entity<Shell>,
        &mut gpui::VisualTestContext,
        [yapp_domain::ChannelId; 2],
        tokio::runtime::Runtime,
        tempfile::TempDir,
    ) {
        use yapp_client_core::cache::Cache;
        use yapp_domain::{ChannelKind, ClientMessageId, Role, Seq, UserId, WorkspaceId};
        use yapp_protocol::http::{ChannelDto, MessageDto, UserDto, WorkspaceDto};
        // One thread, run only while the test blocks on it: the shell's background work
        // never wakes the test's scheduler from another thread.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        let ws = WorkspaceId::new();
        let ids = [yapp_domain::ChannelId::new(), yapp_domain::ChannelId::new()];
        let me = UserDto {
            id: UserId::new(),
            username: "me".into(),
            display_name: "Me".into(),
            avatar: None,
            bot: false,
        };
        rt.block_on(async {
            let cache = Cache::open(&path).unwrap();
            let channel = |id, name: &str| ChannelDto {
                id,
                workspace_id: ws,
                name: name.into(),
                kind: ChannelKind::Public,
                medium: Default::default(),
                latest_seq: Seq::ZERO,
                last_read_seq: Seq::ZERO,
                topic: String::new(),
                muted: false,
            };
            let workspace = WorkspaceDto {
                id: ws,
                name: "W".into(),
                role: Role::Member,
                sign_up_allowed: false,
                channels: vec![channel(ids[0], "general"), channel(ids[1], "random")],
            };
            cache.upsert_directory(vec![workspace], vec![]).await.unwrap();
            let messages = ids.iter().flat_map(|&ch| {
                let me = me.clone();
                (1..=3).map(move |n| MessageDto {
                    forum_post: None,
                    components: Vec::new(),
                    id: MessageId::new(),
                    channel_id: ch,
                    seq: Seq::try_from(n).ok(),
                    author: me.clone(),
                    client_message_id: ClientMessageId::new(),
                    body: format!("message {n}"),
                    created_at: time::macros::datetime!(2026-12-18 10:00 UTC)
                        + time::Duration::seconds(n),
                    edited_at: None,
                    deleted: false,
                    rev: 0,
                    attachments: Vec::new(),
                    reply_to: None,
                    reactions: None,
                    gif: None,
                    call: None,
                    thread_root: None,
                    thread_seq: None,
                    thread: None,
                    poll: None,
                    silent: false,
                })
            });
            cache.apply_messages(messages.collect()).await.unwrap();
            cache.close().await;
        });
        let client = rt
            .block_on(yapp_client_core::ClientHandle::open_offline(&path, me.id))
            .unwrap();
        let handle = rt.handle().clone();
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Default::default(), window, cx)
        });
        cx.run_until_parked();
        (shell, cx, ids, rt, dir)
    }

    /// Bug: with the composer at rest, switching channels made it flash open and shut.
    /// A switch you didn't type in leaves it as it was, at every step.
    #[gpui::test]
    fn switching_channels_leaves_a_resting_composer_at_rest(cx: &mut gpui::TestAppContext) {
        let (shell, cx, [general, random], rt, _dir) = shell_with_two_channels(cx);
        let drawn = |cx: &mut gpui::VisualTestContext| {
            cx.read(|cx| shell.read(cx).forms_drawn.borrow_mut().drain(..).collect::<Vec<_>>())
        };
        // Let the shell's background work (loading the channel's people, commands,
        // widgets) finish, checking the composer after every step of it.
        let settle = |cx: &mut gpui::VisualTestContext, what: &str| {
            for step in 0..20 {
                rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
                cx.run_until_parked();
                let now = cx.update(|window, cx| {
                    shell.read(cx).composer_opens(ComposeTarget::Channel, window, cx)
                });
                assert_eq!(now, resting(), "{what}, step {step}");
            }
        };
        let opens = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                shell
                    .read(cx)
                    .composer_opens(ComposeTarget::Channel, window, cx)
            })
        };
        // At rest: the caret is in the message list, as after clicking a message.
        cx.update(|window, cx| window.focus(&shell.read(cx).list_focus.clone(), cx));
        cx.run_until_parked();
        assert_eq!(opens(cx), resting());
        drawn(cx);
        for to in [random, general, random] {
            shell.update(cx, |shell, cx| shell.select_channel(to, cx));
            assert_eq!(opens(cx), resting(), "as the switch lands");
            settle(cx, "once it has settled");
        }
        // And by clicking the sidebar, as you would.
        for name in ["general", "random", "general"] {
            let row = cx
                .debug_bounds(Box::leak(format!("sidebar {name}").into_boxed_str()))
                .expect("the channel's sidebar row");
            cx.simulate_mouse_down(row.center(), gpui::MouseButton::Left, Default::default());
            assert_eq!(opens(cx), resting(), "pressed on {name}");
            cx.simulate_mouse_up(row.center(), gpui::MouseButton::Left, Default::default());
            assert_eq!(opens(cx), resting(), "clicked {name}");
            settle(cx, &format!("{name} settled"));
            let now = if name == "general" { general } else { random };
            assert_eq!(cx.read(|cx| shell.read(cx).channel), Some(now));
        }
        for start in ["nothing", "shell"] {
            cx.update(|window, cx| match start {
                "nothing" => window.blur(cx),
                _ => window.focus(&shell.read(cx).focus.clone(), cx),
            });
            cx.run_until_parked();
            assert_eq!(opens(cx), resting(), "{start} focused");
            for name in ["random", "general"] {
                let row = cx
                    .debug_bounds(Box::leak(format!("sidebar {name}").into_boxed_str()))
                    .expect("the channel's sidebar row");
                cx.simulate_mouse_down(row.center(), gpui::MouseButton::Left, Default::default());
                assert_eq!(opens(cx), resting(), "{start}: pressed on {name}");
                cx.simulate_mouse_up(row.center(), gpui::MouseButton::Left, Default::default());
                assert_eq!(opens(cx), resting(), "{start}: clicked {name}");
                settle(cx, &format!("{start}: {name} settled"));
            }
        }
        let frames = drawn(cx);
        assert!(!frames.is_empty(), "frames were drawn");
        assert!(frames.iter().all(|open| !open), "a frame drew it open: {frames:?}");
    }

    /// /remind's pills, then an option-less command picked: none of /remind's carry
    /// over into it (or are sent with it).
    #[gpui::test]
    fn picking_another_command_drops_the_last_ones_pills(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use time::macros::datetime;
        use yapp_protocol::interactions::{CommandOptionDto, OptionKindDto};
        let theme = crate::theme::Theme::load(false);
        let input = cx.update(|cx| {
            cx.new(|cx| {
                crate::text_input::TextInput::new("Message", crate::shell::input_colors(&theme), cx)
            })
        });
        let mut composer = ComposerState::new(input);
        let who = CommandOptionDto {
            name: "who".into(),
            kind: OptionKindDto::Person,
            required: true,
            hint: None,
            choices: vec![],
        };
        let now = datetime!(2026-12-16 14:10);
        composer.options = Some(OptionForm::new(vec![who], "@bob", now));
        let roll = PickedCommand {
            installation_id: None,
            name: "roll".into(),
        };
        cx.update(|cx| composer.use_command(roll, "2d6", cx));
        assert!(composer.options.is_none());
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
