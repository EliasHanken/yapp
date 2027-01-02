//! Sending later from the composer (#165): schedule the draft at a quick time, open the
//! "Pick a time…" form, change or cancel a scheduled message, and say what happened (a
//! toast with Undo when scheduled; once, when the server couldn't send one). The rules
//! and the list are client-core's; this only routes them to the composer and the toast.

use std::rc::Rc;

use gpui::{Context, Window};
use time::{OffsetDateTime, PrimitiveDateTime};
use yapp_client_core::cache::Timeline;
use yapp_client_core::scheduled::form::{edit_scheduled_form, later_text, send_later_form};
use yapp_client_core::scheduled::when::describe;
use yapp_client_core::{ClientError, SendOptions};
use yapp_domain::{ChannelId, MessageBody, ScheduledMessageId};
use yapp_protocol::scheduled::ScheduledMessageDto;

use crate::command_form::FormFor;
use crate::composer::ComposeTarget;
use crate::local_time;
use crate::shell::Shell;
use crate::ui::toast::OnUndo;

/// A scheduled message you'd change or cancel isn't waiting any more.
pub(crate) const SENT_ALREADY: &str = "Already sent, or cancelled somewhere else";

impl Shell {
    /// Schedule the channel composer's text for `at` on the wall clock. Text only: files
    /// and GIFs are sent at once. The composer empties at once; if the server refuses,
    /// the text comes back with the reason.
    pub(crate) fn schedule_draft(
        &mut self,
        at: PrimitiveDateTime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel else {
            return;
        };
        if let Some(why) = self.why_not_later(channel) {
            self.show_problem(why);
            return cx.notify();
        }
        if self.asks_agent().is_some() {
            self.show_problem("An agent can't be asked later. Send it when you want it done");
            return cx.notify();
        }
        self.composer.input.update(cx, |i, cx| i.ends_word(cx));
        let draft = self.composer.input.read(cx).text().to_owned();
        let text = match later_text(&draft) {
            Ok(text) => text.to_owned(),
            Err(why) => {
                self.show_problem(why);
                return cx.notify();
            }
        };
        if let Err(e) = MessageBody::parse(&text) {
            self.show_problem(format!("Can't schedule: {e}"));
            return cx.notify();
        }
        let Some(at) = local_time::instant(at) else {
            self.show_problem("That time doesn't exist here");
            return cx.notify();
        };
        self.drop_problem();
        self.composer.input.update(cx, |c, cx| c.clear(window, cx));
        let goes = self.goes(ComposeTarget::Channel);
        let replying_to = self.composer.take_reply();
        let options = SendOptions {
            reply_to: goes.reply_to,
            thread_root: goes.thread_root,
            ..SendOptions::default()
        };
        let client = self.client.clone();
        let typed = draft;
        let job = self
            .rt
            .spawn(async move { client.schedule_message(channel, &text, at, options).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                let failure = match result {
                    Ok(Ok(scheduled)) => return s.scheduled_done(&scheduled, true, cx),
                    Ok(Err(e)) => crate::errors::sentence(&e.to_string()),
                    Err(e) => e.to_string(),
                };
                // Back as it was, if nothing else was begun meanwhile.
                let empty = s.composer.input.read(cx).text().is_empty();
                if s.channel == Some(channel) && empty {
                    s.composer.input.update(cx, |c, cx| c.set_text(typed, cx));
                    s.composer.reply_again(replying_to);
                    s.focus_composer(window, cx);
                }
                s.show_problem(format!("Not scheduled: {failure}"));
                cx.notify();
            });
        })
        .detach();
    }

    /// Why the draft in `channel` can't be sent later, if it can't: only text can.
    fn why_not_later(&self, channel: ChannelId) -> Option<&'static str> {
        let timeline = Timeline::Channel(channel);
        let carries = !self.composer.model().attachments().is_empty()
            || self.draft_gifs.get(timeline).is_some()
            || self.voice_message_ready(timeline);
        carries.then_some("Files, GIFs and voice messages go at once: only text can be sent later")
    }

    /// "Pick a time…": the draft becomes the form's message, the caret waits for when.
    pub(crate) fn open_send_later_form(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        if let Some(why) = self.why_not_later(channel) {
            self.show_problem(why);
            return cx.notify();
        }
        if self.asks_agent().is_some() {
            self.show_problem("An agent can't be asked later. Send it when you want it done");
            return cx.notify();
        }
        self.composer.input.update(cx, |i, cx| i.ends_word(cx));
        let draft = self.composer.input.read(cx).text().to_owned();
        let text = match later_text(&draft) {
            Ok(text) => text.to_owned(),
            Err(why) => {
                self.show_problem(why);
                return cx.notify();
            }
        };
        self.open_form(
            ComposeTarget::Channel,
            send_later_form(&text),
            FormFor::SendLater,
            cx,
        );
    }

    /// Change scheduled message `id`: its text and time in the composer's form.
    pub(crate) fn change_scheduled(&mut self, id: ScheduledMessageId, cx: &mut Context<Self>) {
        let Some(m) = self.client.scheduled().into_iter().find(|m| m.id == id) else {
            return self.show_toast(SENT_ALREADY, None, cx);
        };
        let form = edit_scheduled_form(&m.body, local_time::wall_clock(m.send_at));
        self.open_form(ComposeTarget::Channel, form, FormFor::EditScheduled(id), cx);
    }

    /// Cancel scheduled message `id` (or remove one that couldn't be sent). One that isn't
    /// waiting any more was sent.
    pub(crate) fn cancel_scheduled(&mut self, id: ScheduledMessageId, cx: &mut Context<Self>) {
        if self.client.scheduled().iter().all(|m| m.id != id) {
            return self.show_toast(SENT_ALREADY, None, cx);
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.cancel_scheduled(id).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => s.show_toast("Won't be sent", None, cx),
                    Ok(Err(ClientError::NotFound)) => s.show_toast(SENT_ALREADY, None, cx),
                    Ok(Err(e)) => s.show_failure(Some("Not cancelled"), &e, cx),
                    Err(e) => s.show_problem(format!("Not cancelled: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `scheduled` was just scheduled (`new`) or changed: say when it goes. A new one
    /// can be taken back from the toast.
    pub(crate) fn scheduled_done(
        &mut self,
        scheduled: &ScheduledMessageDto,
        new: bool,
        cx: &mut Context<Self>,
    ) {
        let when = say_when(scheduled.send_at);
        let id = scheduled.id;
        let (text, undo): (String, Option<OnUndo<Self>>) = match new {
            true => (
                format!("Scheduled for {when}"),
                Some(Rc::new(move |this, _, cx| this.cancel_scheduled(id, cx))),
            ),
            false => (format!("Will be sent {when}"), None),
        };
        self.show_toast(text, undo, cx);
    }

    /// Your scheduled messages changed; `newly_failed` couldn't be sent: say so once.
    pub(crate) fn scheduled_changed(
        &mut self,
        newly_failed: &[ScheduledMessageDto],
        cx: &mut Context<Self>,
    ) {
        if let Some(first) = newly_failed.first() {
            let why = first.failed.as_deref().unwrap_or_default();
            let text = match newly_failed.len() {
                1 => format!("A scheduled message wasn't sent. {why}"),
                n => format!("{n} scheduled messages weren't sent"),
            };
            self.show_toast(text, None, cx);
        }
        cx.notify();
    }

    /// A channel or conversation as the scheduled list names it.
    pub(crate) fn place_name(&self, channel: ChannelId) -> String {
        let named = (self.workspaces.iter().flat_map(|w| &w.channels))
            .find(|c| c.id == channel)
            .map(crate::voice::prose_name);
        named
            .or_else(|| {
                (self.directs.iter().find(|d| d.id == channel))
                    .map(|d| crate::people::conversation_name(&d.others))
            })
            .unwrap_or_else(|| "A conversation you left".to_owned())
    }
}

/// `at` as the person reads it: "today 17:00", "tomorrow 09:00", "Mon 09:00".
fn say_when(at: OffsetDateTime) -> String {
    describe(local_time::wall_clock(at), local_time::now())
}
