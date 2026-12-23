//! A command's arguments as a form in the composer (#165 step c): `/poll` turns the
//! composer into chips (the question, each option, "+ option"), then "One choice ▾" and
//! "Ends in ▾". Tab moves to the next field, Enter posts, Esc goes back to plain text.
//! The form is client-core's `ArgForm` (general, any command's); this view keeps the
//! composer's input in the field the caret is in, routes the keys, draws the chips, and
//! sends what the form says ([`FormFor`]): a new poll or an edit of one (`polls::form`),
//! a message to send later or a change to one (`scheduled::form`, #165), or when to be
//! reminded of a message (`reminders::form`, beta slice 9).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::commands::BuiltinCommand;
use yapp_client_core::composer::{ArgForm, ArgKind, ArgSpec, Field, ListKey};
use yapp_client_core::polls::form::{new_poll, new_poll_form, poll_edit};
use yapp_client_core::polls::{PollAt, PollPlace};
use yapp_client_core::reminders::form::read_remind_form;
use yapp_client_core::scheduled::form::read_form;
use yapp_client_core::{ClientError, SendOptions};
use yapp_domain::{MessageId, ScheduledMessageId};
use yapp_protocol::reminders::ReminderDto;
use yapp_protocol::scheduled::{EditScheduledRequest, ScheduledMessageDto};

use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::reminders::UndoSet;
use crate::reply_place::Goes;
use crate::shell::Shell;
use crate::text_input::MESSAGE_ROW;
use crate::theme::Theme;
use crate::ui::shortcut;

/// What a composer's open form does when sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FormFor {
    /// Posts a new poll.
    #[default]
    NewPoll,
    /// Changes this poll.
    EditPoll(PollAt),
    /// Schedules the message (#165).
    SendLater,
    /// Changes this scheduled message.
    EditScheduled(ScheduledMessageId),
    /// Sets a reminder on this message (beta slice 9).
    Remind {
        message: MessageId,
        unless_replied: bool,
    },
}

/// What a form made, to say so.
enum Made {
    Nothing,
    Scheduled(ScheduledMessageDto),
    /// A reminder set, and what Undo does.
    Reminder(Box<ReminderDto>, UndoSet),
}

impl FormFor {
    /// Whether it changes something that exists, rather than sending what was typed:
    /// then what was being written waits under it.
    fn edits(self) -> bool {
        matches!(
            self,
            FormFor::EditPoll(_) | FormFor::EditScheduled(_) | FormFor::Remind { .. }
        )
    }
}

impl Shell {
    /// What `target`'s message box shows while it's empty and no form is open.
    pub(crate) fn placeholder_in(&self, target: ComposeTarget) -> String {
        match target {
            ComposeTarget::Channel => self.composer_placeholder(),
            ComposeTarget::Thread => {
                let is_room = |channel| self.client.room(channel).is_some();
                crate::rooms::thread_placeholder(self.channel.is_some_and(is_room)).to_owned()
            }
        }
    }

    /// `builtin` was used in `target`'s composer with `args` after its name: its form.
    pub(crate) fn open_command_form(
        &mut self,
        target: ComposeTarget,
        builtin: BuiltinCommand,
        args: &str,
        cx: &mut Context<Self>,
    ) {
        if builtin == yapp_client_core::commands::POLL {
            self.open_form(target, new_poll_form(args), FormFor::NewPoll, cx);
        }
    }

    /// Fill in `form` in `target`'s composer, to do what `purpose` says.
    pub(crate) fn open_form(
        &mut self,
        target: ComposeTarget,
        form: ArgForm,
        purpose: FormFor,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.stop_suggesting(cx);
        composer.drop_command(cx);
        // An edit opens over whatever was being written: kept for after.
        if purpose.edits() && composer.model().form().is_none() {
            composer.form_stash = Some(composer.input.read(cx).text().to_owned());
        }
        composer.form_for = purpose;
        composer.form_busy = false;
        composer.model_mut().open_form(form);
        self.drop_problem_in(target);
        self.show_focused_field(target, cx);
    }

    /// Whether `target`'s composer has a form open.
    pub(crate) fn has_form(&self, target: ComposeTarget) -> bool {
        self.composer(target)
            .is_some_and(|c| c.model().form().is_some())
    }

    /// The input changed while a form is open: what's typed goes into the field the
    /// caret is in. Returns whether a form took it.
    pub(crate) fn form_typed(&mut self, target: ComposeTarget, cx: &mut Context<Self>) -> bool {
        let Some(composer) = self.composer_mut(target) else {
            return false;
        };
        let text = composer.input.read(cx).text().to_owned();
        let busy = composer.form_busy;
        let Some(form) = composer.model_mut().form_mut() else {
            return false;
        };
        if busy {
            // Sent: what it says can't change until the server answers.
            let sent = form.focused_text().unwrap_or_default().to_owned();
            composer.input.update(cx, |c, cx| c.set_text(sent, cx));
            return true;
        }
        if !form.type_text(&text) && !text.is_empty() {
            // On a pick there's nothing to type into.
            composer.input.update(cx, |c, cx| c.set_text("", cx));
        }
        cx.notify();
        true
    }

    /// A key for `target`'s form (Tab; ↑ ↓ on a pick). Returns whether a form took it.
    pub(crate) fn form_key(
        &mut self,
        target: ComposeTarget,
        key: ListKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.has_form(target) {
            return false;
        }
        if self.composer(target).is_some_and(|c| c.form_busy) {
            return true;
        }
        match key {
            ListKey::Tab => self.change_form(target, ArgForm::next, cx),
            ListKey::Up | ListKey::Down => {
                let by = if key == ListKey::Up { -1 } else { 1 };
                self.change_form(target, |f| f.cycle(f.focus().arg, by), cx)
            }
            ListKey::Enter => self.submit_form(target, window, cx),
            ListKey::Escape => self.close_form(target, cx),
            ListKey::Home | ListKey::End => {}
        }
        true
    }

    /// Change `target`'s form with `f` (Tab, a click on a field, a pick): the input
    /// follows the field the caret is in.
    fn change_form(
        &mut self,
        target: ComposeTarget,
        f: impl FnOnce(&mut ArgForm),
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self
            .composer_mut(target)
            .and_then(|c| c.model_mut().form_mut())
        else {
            return;
        };
        f(form);
        self.show_focused_field(target, cx);
    }

    /// The input shows the text of the field the caret is in, with its placeholder; on
    /// a pick, ↑ ↓ and Enter come here as list keys.
    fn show_focused_field(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let Some(composer) = self.composer(target) else {
            return;
        };
        let Some(form) = composer.model().form() else {
            return;
        };
        let spec = form.spec().args.get(form.focus().arg);
        let text = form.focused_text().map(str::to_owned);
        let on_pick = text.is_none();
        let placeholder = spec.map(|a| a.placeholder).unwrap_or_default();
        composer.input.update(cx, |input, cx| {
            input.set_text(text.unwrap_or_default(), cx);
            input.set_placeholder(placeholder, cx);
            input.set_list_open(on_pick);
        });
        cx.notify();
    }

    /// Esc: back to plain text, the question kept as the text so nothing typed is lost.
    pub(crate) fn close_form(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let placeholder = self.placeholder_in(target);
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let Some(form) = composer.model_mut().close_form() else {
            return;
        };
        composer.form_for = FormFor::default();
        composer.form_busy = false;
        let text = composer
            .form_stash
            .take()
            .unwrap_or_else(|| form.text(0).to_owned());
        composer.input.update(cx, |input, cx| {
            input.set_list_open(false);
            input.set_placeholder(placeholder, cx);
            input.set_text(text, cx);
        });
        self.drop_problem_in(target);
        cx.notify();
    }

    /// Enter with a form open: do what it's for. What's wrong with it is said under the
    /// composer, and the form stays.
    pub(crate) fn submit_form(
        &mut self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self.composer(target) else {
            return;
        };
        let Some(form) = composer.model().form().cloned() else {
            return;
        };
        if composer.form_busy {
            return;
        }
        let Some(channel) = self.timeline_of(target).map(|t| t.channel()) else {
            return;
        };
        let purpose = composer.form_for;
        let Goes {
            reply_to,
            thread_root,
        } = self.goes(target);
        let client = self.client.clone();
        // What it does, answering what it made, to say so.
        let job = match purpose {
            FormFor::NewPoll => match new_poll(&form) {
                Ok(poll) => {
                    let place = PollPlace {
                        thread_root,
                        reply_to,
                    };
                    self.rt.spawn(async move {
                        let sent = client.send_poll(channel, place, poll).await;
                        sent.map(|()| Made::Nothing)
                    })
                }
                Err(why) => return self.form_problem(target, why, cx),
            },
            FormFor::EditPoll(at) => match poll_edit(&form) {
                Ok((question, options)) => self.rt.spawn(async move {
                    let edited = client.edit_poll(at, &question, Some(options)).await;
                    edited.map(|()| Made::Nothing)
                }),
                Err(why) => return self.form_problem(target, why, cx),
            },
            FormFor::SendLater | FormFor::EditScheduled(_) => {
                let read = read_form(&form, crate::local_time::now()).and_then(|(text, at)| {
                    let at =
                        crate::local_time::instant(at).ok_or("That time doesn't exist here")?;
                    Ok((text, at))
                });
                let (text, at) = match read {
                    Ok(read) => read,
                    Err(why) => return self.form_problem(target, why.to_string(), cx),
                };
                self.rt.spawn(async move {
                    let done: Result<ScheduledMessageDto, ClientError> = match purpose {
                        FormFor::EditScheduled(id) => {
                            let edit = EditScheduledRequest {
                                body: Some(text),
                                send_at: Some(at),
                                silent: None,
                            };
                            client.edit_scheduled(id, edit).await
                        }
                        _ => {
                            let options = SendOptions {
                                reply_to,
                                thread_root,
                                ..SendOptions::default()
                            };
                            client.schedule_message(channel, &text, at, options).await
                        }
                    };
                    done.map(Made::Scheduled)
                })
            }
            FormFor::Remind {
                message,
                unless_replied,
            } => {
                let read = read_remind_form(&form, crate::local_time::now()).and_then(|at| {
                    crate::local_time::instant(at).ok_or("That time doesn't exist here".into())
                });
                let at = match read {
                    Ok(at) => at,
                    Err(why) => return self.form_problem(target, why, cx),
                };
                let before = self.client.reminder_on(message);
                let undo = UndoSet::of(before.as_ref(), time::OffsetDateTime::now_utc());
                self.rt.spawn(async move {
                    let set = client.remind_me(channel, message, at, unless_replied).await;
                    set.map(|set| Made::Reminder(Box::new(set), undo))
                })
            }
        };
        if let Some(composer) = self.composer_mut(target) {
            composer.form_busy = true;
        }
        self.drop_problem_in(target);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                // Still open there (moving on closes it); it couldn't change while out.
                let same = s
                    .composer(target)
                    .is_some_and(|c| c.form_busy && c.form_for == purpose);
                if let Some(composer) = s.composer_mut(target) {
                    composer.form_busy = false;
                }
                let what = match purpose {
                    FormFor::NewPoll => "Not posted",
                    FormFor::SendLater => "Not scheduled",
                    FormFor::Remind { .. } => "No reminder set",
                    FormFor::EditPoll(_) | FormFor::EditScheduled(_) => "Not saved",
                };
                match result {
                    Ok(Ok(made)) => {
                        if same {
                            s.form_sent(target, window, cx);
                        }
                        match made {
                            Made::Nothing => {}
                            Made::Scheduled(scheduled) => {
                                s.scheduled_done(&scheduled, purpose == FormFor::SendLater, cx)
                            }
                            Made::Reminder(set, undo) => s.reminder_set(&set, undo, cx),
                        }
                    }
                    Ok(Err(e)) => s.show_failure_in(target, what, &e, cx),
                    Err(e) => s.show_problem_in(target, format!("{what}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The form went out: the composer is empty again, and answers nothing.
    fn form_sent(&mut self, target: ComposeTarget, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = self.placeholder_in(target);
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.model_mut().close_form();
        // An edit leaves what was being written as it was; anything else was the draft.
        let stash = composer.form_stash.take();
        if !std::mem::take(&mut composer.form_for).edits() {
            composer.take_reply();
        }
        composer.input.update(cx, |input, cx| {
            input.set_list_open(false);
            input.set_placeholder(placeholder, cx);
            match stash {
                Some(text) => input.set_text(text, cx),
                None => input.clear(window, cx),
            }
        });
    }

    fn form_problem(&mut self, target: ComposeTarget, why: String, cx: &mut Context<Self>) {
        self.show_problem_in(target, why);
        cx.notify();
    }

    /// The form in `target`'s composer, as C2 draws it: the command's pill and a chip
    /// per field (the one with the caret holds the input), then the picks and the keys.
    pub(crate) fn render_form(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let composer = self.composer(target)?;
        let form = composer.model().form()?;
        let t = self.theme;
        let c = t.colors;
        let spec = form.spec();
        let mut chips: Vec<AnyElement> = vec![
            div()
                .flex_none()
                .px(Theme::space(2))
                .py(px(3.0))
                .rounded(px(t.radius.sm))
                .bg(c.accent_pill)
                .text_color(c.accent_text)
                .font_weight(FontWeight::MEDIUM)
                .child(spec.title)
                .into_any_element(),
        ];
        let mut picks: Vec<AnyElement> = Vec::new();
        for (arg, arg_spec) in spec.args.iter().enumerate() {
            match arg_spec.kind {
                ArgKind::Text => chips.push(self.text_chip(target, form, Field::arg(arg), cx)),
                ArgKind::List { .. } => {
                    for item in 0..form.items(arg).len() {
                        chips.push(self.text_chip(target, form, Field { arg, item }, cx));
                    }
                    if form.can_add(arg) {
                        chips.push(add_chip(target, arg, arg_spec, &t, cx));
                    }
                }
                ArgKind::Pick { .. } => picks.push(self.pick_chip(target, form, arg, cx)),
            }
        }
        let busy = composer.form_busy;
        let keys = format!(
            "{} next · {} {} · {} back to text",
            shortcut::label(crate::keys::FILL_IN.shown()),
            shortcut::label(crate::keys::SEND.shown()),
            if busy { "sending…" } else { spec.submit },
            shortcut::label(crate::keys::LEAVE_TEXT.shown()),
        );
        Some(
            div()
                .id(("command-form", target as usize))
                .role(Role::Group)
                .aria_label(SharedString::from(format!("{} form", spec.title)))
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .px(Theme::space(3))
                .py(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(Theme::space(1))
                        .children(chips),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(Theme::space(1))
                        .text_size(px(t.size.caption))
                        .children(picks)
                        .child(div().flex_1())
                        .child(
                            div()
                                .debug_selector(|| "form-keys".into())
                                .min_w_0()
                                .text_color(c.muted)
                                .child(keys),
                        ),
                )
                .into_any_element(),
        )
    }

    /// One text field: its words, or its placeholder; the one with the caret holds the
    /// input and has the accent border. A click puts the caret there.
    fn text_chip(
        &self,
        target: ComposeTarget,
        form: &ArgForm,
        field: Field,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let focused = form.focus() == field;
        let spec = form.spec().args.get(field.arg);
        let name = spec.map(|a| a.name).unwrap_or_default();
        let text = form.text_at(field).unwrap_or_default().to_owned();
        let label = match spec.map(|a| a.kind) {
            Some(ArgKind::List { .. }) => format!("{name} {}", field.item + 1),
            _ => name.to_owned(),
        };
        let chip = div()
            .id(SharedString::from(format!(
                "form-{}-{}-{}",
                target as usize, field.arg, field.item
            )))
            .role(Role::TextInput)
            .aria_label(SharedString::from(label))
            .min_w(px(64.0))
            .max_w_full()
            .px(Theme::space(2))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .line_height(px(MESSAGE_ROW))
            .map(|d| match focused {
                // Room to type: the input fills what's left of the row.
                true => d.flex_1().min_w(px(180.0)).border_color(c.focus_ring),
                false => d
                    .border_color(c.line)
                    .cursor_text()
                    .hover(|s| s.bg(c.hover)),
            });
        match (focused, self.composer(target)) {
            (true, Some(composer)) => chip.child(composer.input.clone()).into_any_element(),
            _ => {
                let placeholder = spec.map(|a| a.placeholder).unwrap_or_default();
                chip.map(|d| match text.is_empty() {
                    true => d.text_color(c.muted).child(placeholder),
                    false => d.text_color(c.text).child(text),
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change_form(
                        target,
                        |f| {
                            f.focus_on(field);
                        },
                        cx,
                    );
                    this.focus_composer_of(target, window, cx);
                }))
                .into_any_element()
            }
        }
    }

    /// One pick ("One choice ▾"): a click steps to the next value; with the caret on
    /// it, ↑ ↓ do too. The input waits inside it, unseen, so the keys keep working.
    fn pick_chip(
        &self,
        target: ComposeTarget,
        form: &ArgForm,
        arg: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let focused = form.focus() == Field::arg(arg);
        let name = form
            .spec()
            .args
            .get(arg)
            .map(|a| a.name)
            .unwrap_or_default();
        let value = form.picked_label(arg);
        div()
            .id(SharedString::from(format!(
                "form-{}-pick-{arg}",
                target as usize
            )))
            .role(Role::ComboBox)
            .aria_label(SharedString::from(format!("{name}: {value}")))
            .flex()
            .items_center()
            .gap(px(3.0))
            .px(Theme::space(2))
            .py(px(2.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(if focused {
                c.focus_ring
            } else {
                gpui::transparent_black()
            })
            .text_color(c.soft)
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .child(value)
            .child(icon(Icon::Unfold, 12.0, c.muted))
            .when_some(
                focused.then(|| self.composer(target)).flatten(),
                |d, composer| {
                    d.child(
                        div()
                            .w(px(0.0))
                            .overflow_hidden()
                            .child(composer.input.clone()),
                    )
                },
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_form(
                    target,
                    |f| {
                        f.focus_on(Field::arg(arg));
                        f.cycle(arg, 1);
                    },
                    cx,
                );
                this.focus_composer_of(target, window, cx);
            }))
            .into_any_element()
    }
}

/// "+ option": a dashed chip that adds an item to list `arg` and puts the caret in it.
fn add_chip(
    target: ComposeTarget,
    arg: usize,
    spec: &ArgSpec,
    t: &Theme,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let c = t.colors;
    let label = format!("+ {}", spec.placeholder.to_lowercase());
    div()
        .id(SharedString::from(format!(
            "form-{}-add-{arg}",
            target as usize
        )))
        .role(Role::Button)
        .aria_label(SharedString::from(format!(
            "Add {}",
            spec.placeholder.to_lowercase()
        )))
        .px(Theme::space(2))
        .py(px(3.0))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_dashed()
        .border_color(c.line)
        .text_color(c.muted)
        .line_height(px(MESSAGE_ROW))
        .cursor_pointer()
        .hover(|s| s.bg(c.hover).text_color(c.soft))
        .child(label)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.change_form(
                target,
                |f| {
                    f.add_item(arg);
                },
                cx,
            );
            this.focus_composer_of(target, window, cx);
        }))
        .into_any_element()
}
