//! Composer: validates locally, queues text through client-core or sends a draft with
//! files or a GIF at once, shows errors and delivery hints. Its state is client-core's
//! composer model (#165); its look is "Composer, ours" (M3 slice 11): a raised surface
//! with a hairline that brightens while you write, no coloured ring. At rest one line;
//! while you write, the reply line, the text, the files and one row of tools
//! (`composer_tools.rs`), or a command's chip and who answers it (`command_chip.rs`).
//! Delivery state of sent messages is shown on the rows themselves.

use gpui::{
    AnimationExt as _, AnimationPhase, AnyElement, App, Context, Entity, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use yapp_client_core::cache::Timeline;
use yapp_client_core::commands::{OptionForm, PickedCommand, command_text};
use yapp_client_core::composer::{Answer, Chip, Composer, Suggesting};
use yapp_client_core::{ClientError, SendOptions, StuckFile, TRYING_OUT, name_of};
use yapp_domain::{InstallationId, MessageBody, MessageId};

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::composer_tools::TOOL_ROW;
use crate::confirm::{Confirmation, asks};
use crate::draft_gif::DraftGif;
use crate::drafts::left_of;
use crate::edit_lost::NOT_SENT;
use crate::icons::{Icon, icon};
use crate::message_list::PENDING_GRACE_MS;
use crate::motion::{self, between};
use crate::sections::Part;
use crate::shell::Shell;
use crate::text_input::{MESSAGE_ROW, TextInput};
use crate::theme::Theme;
use crate::ui::press::pointed_fill;
use crate::ui::shortcut;
use crate::ui::tooltip::Tips as _;

/// Where you write and read: the open channel, or the thread open beside it. Names a
/// composer, and the list of messages above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// The draft was a command at its last change, so typing on isn't starting one.
    pub(crate) writes_command: bool,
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
    /// You've been writing in it here: it stays open when something else gets the keys
    /// (`composer_rest`).
    pub(crate) stays_open: bool,
}

impl ComposerState {
    pub(crate) fn new(input: Entity<TextInput>) -> ComposerState {
        ComposerState {
            input,
            model: Composer::default(),
            typo_asked: false,
            writes_command: false,
            only_app: None,
            restored_draft: None,
            draft_save: None,
            form_for: Default::default(),
            form_busy: false,
            form_stash: None,
            options: None,
            stays_open: false,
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

    /// The message its next send answers, and where that goes.
    pub(crate) fn replying_to(&self) -> Option<&Answer> {
        match self.model.chip()? {
            Chip::Reply(answer) => Some(answer),
            Chip::Edit(_) => None,
        }
    }

    /// The next send is `answer`.
    pub(crate) fn reply_to(&mut self, answer: Answer) {
        self.model.set_chip(Some(Chip::Reply(answer)));
    }

    /// Say the answer in the thread under its message, or here.
    pub(crate) fn go_in_thread(&mut self, in_thread: bool) {
        if let Some(mut answer) = self.take_reply() {
            answer.go_in_thread(in_thread);
            self.reply_to(answer);
        }
    }

    /// The reply, taken off the draft (it's being sent, or cancelled).
    pub(crate) fn take_reply(&mut self) -> Option<Answer> {
        self.replying_to()?;
        match self.model.take_chip() {
            Some(Chip::Reply(answer)) => Some(answer),
            _ => None,
        }
    }

    /// A send failed or was taken back: it's `answer` again, unless another reply was
    /// begun meanwhile.
    pub(crate) fn reply_again(&mut self, answer: Option<Answer>) {
        if self.model.chip().is_none() {
            self.model.set_chip(answer.map(Chip::Reply));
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
pub(crate) struct Sent {
    /// The whole draft as it was, its text only.
    pub(crate) text: String,
    pub(crate) files: Vec<PathBuf>,
    pub(crate) gif: Option<DraftGif>,
    /// The message it answered.
    pub(crate) answered: Option<MessageId>,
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

    /// Put the caret in `target`'s composer. A panel over the channel's takes the keys in its
    /// place: nobody sees what's written under it.
    pub(crate) fn focus_composer_of(
        &self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let covered = self.panel_over_the_chat() || self.side_covers_the_chat();
        if target == ComposeTarget::Channel && covered && self.focus_panel(window, cx) {
            return;
        }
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
        // Nothing is sent while a role is tried out, so what you wrote stays.
        if self.trying_out.is_some() {
            self.show_problem_in(target, format!("Not sent: {TRYING_OUT}"));
            cx.notify();
            return;
        }
        if composer.model().form().is_some() {
            return self.submit_form(target, window, cx);
        }
        // Slow mode (beta slice 5b): the draft stays until the countdown under the
        // composer ends. A thread's composer has no such line, so it says so.
        if let Some(left) = self.slow_wait(timeline.channel()) {
            if target == ComposeTarget::Thread {
                self.show_problem_in(target, crate::peace::slow_wait_text(left));
            }
            cx.notify();
            return;
        }
        // In a forum, the channel's composer writes a new post (forum slice 1b).
        if target == ComposeTarget::Channel && self.forum.is_some() {
            return self.submit_post(silent, window, cx);
        }
        let draft = composer.draft_text(cx);
        let Some(text) = self.command_or_message(target, &draft, window, cx) else {
            return;
        };
        if self.voice_message_ready(timeline) {
            return self.send_voice_message(target, timeline, text, silent, window, cx);
        }
        let gif = self.draft_gifs.get(timeline).cloned();
        let files = self
            .composer(target)
            .map_or(0, |c| c.model().attachments().len());
        let text = match self.as_sent(target, text, files > 0 || gif.is_some()) {
            Ok(text) => text,
            Err(why) => {
                self.show_problem_in(target, format!("Not sent: {why}"));
                return cx.notify();
            }
        };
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
        let goes = self.goes(target);
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let draft = composer.draft_text(cx);
        // First, so that the words have somewhere to land.
        self.show_answered_thread(target, goes, window, cx);
        self.words_leave(target, goes, &text, false, cx);
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.input.update(cx, |c, cx| {
            c.clear(window, cx);
            c.placeholder_comes(cx);
        });
        let replying_to = composer.take_reply();
        // Undo Send: held as long as this device says, with Undo meanwhile.
        let options = SendOptions {
            reply_to: goes.reply_to,
            thread_root: goes.thread_root,
            also_in_channel,
            silent,
            hold: self.client.undo_send().hold(),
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
                if !matches!(result, Ok(Ok(_))) {
                    s.landings.words_stay(timeline);
                }
                match result {
                    Ok(Ok(queued)) => {
                        if let Some(until) = queued.undo_until {
                            s.offer_undo_send(timeline, queued.message, until, replying_to, cx);
                        }
                        return s.also_send_done(timeline);
                    }
                    Ok(Err(e)) => s.show_failure_in(at, "Not queued", &e, cx),
                    Err(e) => s.show_problem_in(at, format!("Not queued: {e}")),
                }
                s.put_back_unsent(timeline, &draft, NOT_SENT, cx);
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
        let approved = composer.model().approved();
        let answered = composer.replying_to().map(|r| r.message.id);
        let sent_text = composer.draft_text(cx);
        let goes = self.goes(target);
        self.sending.insert(timeline);
        self.words_leave(target, goes, &text, true, cx);
        self.drop_problem_in(target);
        let sent_files = files.clone();
        let client = self.client.clone();
        let channel = timeline.channel();
        // Files and GIFs go at once: Undo Send holds text alone.
        let options = SendOptions {
            reply_to: goes.reply_to,
            thread_root: goes.thread_root,
            also_in_channel: self.also_send_wanted(target),
            silent,
            hold: None,
        };
        let sent_gif = gif.clone();
        let job = self.rt.spawn(async move {
            let uploaded = client
                .upload_attachments(channel, &files, &approved)
                .await?;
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
                if !matches!(result, Ok(Ok(()))) {
                    s.landings.words_stay(timeline);
                }
                match result {
                    Ok(Ok(())) => {
                        let sent = Sent {
                            text: sent_text,
                            files: sent_files,
                            gif: sent_gif,
                            answered,
                        };
                        s.clear_sent(timeline, sent, window, cx);
                        if s.composer_showing(timeline) == Some(target) {
                            s.show_answered_thread(target, goes, window, cx);
                        }
                    }
                    Ok(Err(ClientError::NotesStay { files }))
                        if s.composer_showing(timeline) == Some(target) =>
                    {
                        s.ask_to_send_with_notes(files, target, silent, window, cx);
                    }
                    Ok(Err(e)) => s.show_failure_in(at, "Not sent", &e, cx),
                    Err(e) => s.show_problem_in(at, format!("Not sent: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The files `files` in `target`'s draft have hidden notes that can't be taken out:
    /// ask whether they may go as they are, and then send the draft. A yes is about these,
    /// not about what else is in the draft by then.
    pub(crate) fn ask_to_send_with_notes(
        &mut self,
        files: Vec<StuckFile>,
        target: ComposeTarget,
        silent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // It comes by itself, a moment after Enter: never in place of another question.
        if self.confirming.is_some() {
            let why = ClientError::NotesStay { files };
            return self.show_failure_in(target, "Not sent", &why, cx);
        }
        let timeline = self.timeline_of(target);
        let names: Vec<_> = files.iter().map(|f| name_of(&f.path)).collect();
        let ask = asks::send_with_notes(&names);
        let confirmation = Confirmation::new(ask, cx, move |s: &mut Self, window, cx| {
            // The answer is about this draft, not another that took its place.
            if s.timeline_of(target) != timeline {
                return;
            }
            if let Some(composer) = s.composer_mut(target) {
                composer.model_mut().approve(files.clone());
            }
            s.submit_in(target, silent, window, cx);
        });
        // An Enter meant for the composer must not say yes.
        self.ask(confirmation.or_stay("Cancel"), window, cx);
    }

    /// The draft just sent from `timeline` goes: its files, its GIF and the reply (each
    /// only if it's still the one sent), and its text, but not what was written since. In
    /// the composer showing it, or in the draft kept for it if you moved on meanwhile.
    pub(crate) fn clear_sent(
        &mut self,
        timeline: Timeline,
        sent: Sent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Sent {
            text,
            files,
            gif,
            answered,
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
                if answered.is_some() && composer.replying_to().map(|r| r.message.id) == answered {
                    composer.take_reply();
                }
                let now = composer.draft_text(cx);
                let left = left_of(&now, &text);
                if left != now {
                    composer.drop_command(cx);
                    composer.input.update(cx, |c, cx| match left {
                        "" => c.clear(window, cx),
                        _ => c.set_text(left.to_owned(), cx),
                    });
                }
            }
            None => {
                self.parked_drafts.forget_files(timeline, &files);
                let parked = self
                    .parked_drafts
                    .get(timeline)
                    .and_then(|d| d.chip.as_ref());
                if answered.is_some() && parked.map(|c| c.message().id) == answered {
                    self.parked_drafts.forget_chip(timeline);
                }
                // Its text was saved as its draft: it has gone out.
                self.forget_sent(timeline, &text);
            }
        }
    }

    /// Whether `target`'s composer is open, rather than resting as one line.
    pub(crate) fn is_opened(&self, target: ComposeTarget, cx: &App) -> bool {
        let Some(composer) = self.composer(target) else {
            return false;
        };
        let in_channel = target == ComposeTarget::Channel;
        let model = composer.model();
        Open {
            focused: composer.stays_open,
            palette: self.actions.as_ref().is_some_and(|a| a.target == target),
            send_menu: (in_channel && self.send_menu.is_open())
                || (self.tools_for == target
                    && (self.add_menu.is_open() || self.format_menu.is_open())),
            asks_agent: in_channel && self.asks_agent().is_some(),
            text: !composer.is_blank(cx),
            extras: model.chip().is_some()
                || model.form().is_some()
                || !model.attachments().is_empty()
                || (self.timeline_of(target)).is_some_and(|t| self.voice_message_ready(t)),
        }
        .opened()
    }

    /// `target`'s composer, the channel's or the open thread's (one component, ADR-0015):
    /// at rest one line (⇧⌘J, or Chat and AI, the placeholder and a faint "/ commands"; in the channel
    /// "Scheduled (n)" while you have some); while you write, the reply line, the text,
    /// the files and one row of tools, or a command's chip and who answers it. The ⇧⌘J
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
        let around = match target {
            ComposeTarget::Channel => &self.composer_focus,
            ComposeTarget::Thread => &self.thread_composer_focus,
        };
        let writing = self.is_opened(target, cx);
        let asks = in_channel && self.asks_agent().is_some();
        let offers_ai = in_channel && self.offers_ai();
        let status = self
            .render_voice_message_status(target)
            .or_else(|| match target {
                ComposeTarget::Channel => self.render_channel_status(cx),
                ComposeTarget::Thread => self.render_thread_status(cx),
            });
        let (id, label) = match target {
            ComposeTarget::Channel => ("composer", "Message composer"),
            ComposeTarget::Thread => ("thread-composer", "Thread composer"),
        };
        let frame = frame(&t, focused)
            .id(id)
            .role(Role::Group)
            .aria_label(label)
            .track_focus(around)
            // It only knows whether the keys are inside: a press on it takes them from
            // nobody.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            });
        // Another channel's field isn't this one on its way: it's there at once.
        let place = (self.timeline_of(target)).map(|timeline| timeline.channel().to_string());
        let shape = SharedString::from(format!("shape-{}", place.unwrap_or_default()));
        let is_dark = c.bg.l < 0.5;
        let light = offers_ai.then(|| {
            let runs = self.asked_is_at_work();
            crate::ai_field::light("light", COMPOSER_CORNER, is_dark, asks, runs)
        });
        let frame = if let Some(recording) = self.render_recording_bar(target, window, cx) {
            recording
        } else if writing {
            let reply = self.render_reply_bar(target, cx);
            let voice = self.render_voice_message_draft(target, cx);
            let form = self.render_form(target, cx);
            let text = match form {
                Some(_) => None,
                None => Some(self.render_text_row(target, cx)),
            };
            // Below one line of text the field has room for more, and a press there writes.
            let writes = cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                this.focus_composer_of(target, window, cx)
            });
            let files = (!model.attachments().is_empty())
                .then(|| self.render_pending_files(target, cx).into_any_element());
            let strip = (model.form().is_none()).then(|| self.render_composer_strip(target, cx));
            // It grows into the AI field as one shape: text and tools in one go.
            let opens = if in_channel { self.ai_opens(cx) } else { 1.0 };
            if opens != 1.0 {
                window.request_animation_frame();
            }
            let grown = move |frame: gpui::Stateful<gpui::Div>, at: AnimationPhase| {
                // From one line it's new here, and its own spring begins at the end.
                let ai = at.0 * opens;
                // In light it's white for AI, as the light round it is clearest on that.
                let ground = match is_dark {
                    true => c.raised,
                    false => motion::mix(c.raised, c.bg, ai),
                };
                let text = text.map(|text| {
                    div()
                        .min_h(px(between(ONE_LINE, AI_TEXT, ai)))
                        .pt(px(13.0))
                        .pb(px(6.0))
                        .px(px(14.0))
                        .when(asks, |d| d.on_mouse_down(MouseButton::Left, writes))
                        .child(text)
                });
                let strip = strip.map(|strip| {
                    let shown = between(RESTS_HIGHER, TOOL_ROW, opens);
                    div()
                        .flex_none()
                        .when(opens != 1.0, |d| d.h(px(shown)).overflow_hidden())
                        .child(strip)
                });
                frame
                    .bg(ground)
                    .children(reply)
                    .children(voice)
                    .children(form)
                    .children(text)
                    .children(files)
                    .children(strip)
            };
            frame
                .with_spring(shape.clone(), motion::PAGE.to(asks), grown)
                .into_any_element()
        } else {
            let scheduled = in_channel.then(|| self.render_scheduled_pill(true, cx));
            let scheduled = scheduled.flatten();
            frame
                .h(px(AT_REST))
                .pl(px(9.0))
                .pr(px(16.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                // Tab goes to the text first, which opens the box; the button is then
                // after it.
                .child(match offers_ai {
                    true => self.render_chat_or_ai(true, cx),
                    false => actions_button(&t, target, true, cx)
                        .tab_stop(false)
                        .into_any_element(),
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(MESSAGE_ROW))
                        // One line, however narrow the box.
                        .max_h(px(MESSAGE_ROW))
                        .overflow_hidden()
                        .child(composer.input.clone()),
                )
                // Your scheduled messages stay one click away while the box rests.
                .map(|d| match scheduled {
                    Some(scheduled) => d.child(scheduled),
                    None => d.child(
                        div()
                            .flex_none()
                            .text_size(px(t.size.caption))
                            .text_color(c.faint)
                            .child("/ commands"),
                    ),
                })
                .into_any_element()
        };
        // The mouse may come up anywhere after holding the microphone button down.
        let let_go = cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
            this.voice_button_let_go(Instant::now(), cx)
        });
        let let_go = std::rc::Rc::new(let_go);
        let let_go_outside = let_go.clone();
        div()
            .on_mouse_up(MouseButton::Left, move |up, window, cx| {
                let_go(up, window, cx)
            })
            .on_mouse_up_out(MouseButton::Left, move |up, window, cx| {
                let_go_outside(up, window, cx)
            })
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
                    .debug_selector(move || format!("{id}-box"))
                    .relative()
                    .child(self.landings.field_is_here(target))
                    .children(light)
                    .children(self.render_actions(target, cx))
                    .child(frame),
            )
            .children(status.map(|status| {
                div()
                    .pt(Theme::space(1))
                    .text_size(px(t.size.caption))
                    .child(status)
            }))
            // The channel's says so with what may stand in its place (`shell.rs`).
            .when(!in_channel, |d| {
                d.child(self.toast_room.keeps_off(Part::Side))
            })
            .into_any_element()
    }

    /// The line under the channel's composer: what went wrong, else slow mode's
    /// countdown, else the command's state, else which of your agents are at work and who's typing.
    fn render_channel_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.theme.colors;
        let notice = self
            .render_composer_notice(cx)
            .or_else(|| self.render_slow_wait());
        if let Some(first) = notice.or_else(|| self.render_command_state()) {
            return Some(first);
        }
        let typing = self.typing_line();
        let agents = self.render_agents_at_work();
        (typing.is_some() || !agents.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .text_color(c.text)
                .children(agents)
                .children(typing.map(|typing| div().min_w_0().truncate().child(typing)))
                .into_any_element()
        })
    }

    /// The row at the foot of `target`'s open composer: what's wrong with a `/name`,
    /// else (in the channel) a command's "who answers" and Run, else the tools and Send.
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
#[derive(Debug, Default, Clone, Copy)]
struct Open {
    /// The caret is in it, or was since you came here.
    focused: bool,
    /// The ⇧⌘J palette is open over it.
    palette: bool,
    /// One of its menus is open (Send ▾, +): a menu hangs off its tool row, so the row
    /// must show.
    send_menu: bool,
    /// It asks an agent (`ai_field.rs`).
    asks_agent: bool,
    /// There's text in it, or a command.
    text: bool,
    /// A reply line, a command form or files.
    extras: bool,
}

impl Open {
    fn opened(self) -> bool {
        let menus = self.palette || self.send_menu;
        self.focused || menus || self.asks_agent || self.text || self.extras
    }
}

/// How round the composer's corners are: nearly half of its height at rest, and the same
/// while it's open, so it grows without changing its shape.
pub(crate) const COMPOSER_CORNER: f32 = 22.0;
/// How high it is at rest.
const AT_REST: f32 = 48.0;

/// The composer's frame: a soft raised surface without a line around it. While you write in
/// it a hairline shows its edge and a soft shadow lifts it. No coloured ring: colour lives in
/// the caret.
pub(crate) fn frame(t: &Theme, focused: bool) -> gpui::Div {
    let c = t.colors;
    div()
        .flex()
        .flex_col()
        .rounded(px(COMPOSER_CORNER))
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
            false => d.border_color(gpui::transparent_black()),
        })
}

/// How high the text is with one line in it, and at least while the field asks an agent.
const ONE_LINE: f32 = 13.0 + MESSAGE_ROW + 6.0;
const AI_TEXT: f32 = ONE_LINE + 26.0;
/// How much higher than one line the composer is at rest: from there its tools come out.
const RESTS_HIGHER: f32 = AT_REST - 2.0 - ONE_LINE;

/// The size of what you write in the composer: a step up from the 13 px of the page,
/// so writing has room.
pub(crate) const COMPOSER_TEXT: f32 = 14.0;

/// The ⇧⌘J button, at the start of `target`'s composer at rest and of its tool row: the
/// actions palette, for that composer. With its key beside the icon, if `with_key`.
pub(crate) fn actions_button(
    t: &Theme,
    target: ComposeTarget,
    with_key: bool,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id("composer-actions-button")
        .debug_selector(|| "composer-actions-button".into())
        .role(Role::Button)
        .aria_label("Actions")
        .map(crate::ui::focus::reachable)
        .tip(crate::ui::tooltip::Tooltip::with_keys(
            "Actions",
            Some(crate::keys::ACTIONS.shown()),
            *t,
        ))
        .flex_none()
        .h(px(28.0))
        .px(Theme::space(2))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded_full()
        .bg(c.fill)
        .text_color(c.soft)
        .text_size(px(t.size.caption))
        .cursor_pointer()
        .hover(|s| s.bg(pointed_fill(Some(c.fill), t)))
        .child(icon(Icon::Actions, 14.0, c.soft))
        .when(with_key, |d| {
            d.child(shortcut::label(crate::keys::ACTIONS.shown()))
        })
        .on_click(cx.listener(move |this, click, window, cx| {
            this.writing_in = target;
            this.actions_button(click, window, cx)
        }))
}

/// The labelled half of the split at the end of the tool row: `Send ↵`, or `Run ↵`
/// for a command. Without `in_words` it's the arrow alone, and the tooltip says it: drawn,
/// as the key's name is a word of its own away from macOS.
pub(crate) fn send_button(
    label: &'static str,
    in_words: bool,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id("send")
        .debug_selector(|| "send".into())
        .role(Role::Button)
        .aria_label(label)
        .map(crate::ui::focus::reachable)
        .flex_none()
        .h(px(28.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded_full()
        .bg(c.act)
        .text_color(c.on_act)
        .text_size(px(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .map(|d| match in_words {
            true => d.child(label).child(
                div()
                    .text_size(px(t.size.caption - 0.5))
                    .opacity(0.7)
                    .child(shortcut::label(crate::keys::SEND.shown())),
            ),
            false => d
                .tip(crate::ui::tooltip::Tooltip::with_keys(
                    label,
                    Some(crate::keys::SEND.shown()),
                    *t,
                ))
                .child(icon(Icon::Enter, 14.0, c.on_act)),
        })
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
pub(crate) fn notice_line(showing: Option<ComposeTarget>) -> ComposeTarget {
    showing.unwrap_or(ComposeTarget::Channel)
}

#[cfg(test)]
mod meanwhile_tests;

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

    /// ⇧⌘J → Send later on an empty draft: the Send menu takes the keys, so the box isn't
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
