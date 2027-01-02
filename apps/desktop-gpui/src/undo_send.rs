//! Undo Send in the app (beta slice 9): text you send waits in the outbox for this
//! device's hold (Settings › Messages), with a "Sending" toast whose Undo (or ⌘Z) takes
//! it back and puts its text back in the composer. The toast goes a moment before the
//! hold ends, timed from when the hold began, so an Undo it offers still works.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::Context;
use yapp_client_core::cache::Timeline;
use yapp_client_core::composer::{Answer, Chip};
use yapp_client_core::{AgentChoice, TakeBack};
use yapp_domain::ClientMessageId;

use crate::composer::ComposeTarget;
use crate::edit_lost::NOT_SENT;
use crate::shell::Shell;
use crate::ui::toast::OnUndo;

/// How much sooner than the hold's end the toast goes: an Undo near the end would
/// otherwise find the message already on its way.
const MARGIN: Duration = Duration::from_millis(400);

/// How long the toast offering Undo stays, shown at `now` for a message that can be
/// taken back until `until`: timed from the hold itself, so a slow save shortens it.
pub(crate) fn offered_for(until: Instant, now: Instant) -> Duration {
    until.saturating_duration_since(now).saturating_sub(MARGIN)
}

impl Shell {
    /// `message` was just sent from `timeline`, and can be taken back until `until`:
    /// offer to, unless that's (nearly) over already. `answered` is what it replied to,
    /// put back with it: an answer meant for a thread mustn't come back as a message to
    /// everyone.
    pub(crate) fn offer_undo_send(
        &mut self,
        timeline: Timeline,
        message: ClientMessageId,
        until: Instant,
        answered: Option<Answer>,
        cx: &mut Context<Self>,
    ) {
        let offered = offered_for(until, Instant::now());
        if offered.is_zero() {
            return;
        }
        let undo: OnUndo<Self> =
            Rc::new(move |this, _, cx| this.undo_send(timeline, message, answered.clone(), cx));
        self.show_toast_for("Sending", Some(undo), Some(offered), cx);
        self.undo_offered = self.toasts.id().map(|toast| (toast, message));
        self.note_after_the_words(cx);
    }

    /// Something was sent that may have taken what was held before it along: an Undo for that would
    /// do nothing, so it isn't offered any more.
    pub(crate) fn undo_ends_with_its_hold(&mut self, cx: &mut Context<Self>) {
        if let Some((toast, message)) = self.undo_offered
            && !self.client.is_held(message)
        {
            self.toasts.take_back(toast);
            self.undo_offered = None;
            cx.notify();
        }
    }

    pub(crate) fn undo_send(
        &mut self,
        timeline: Timeline,
        message: ClientMessageId,
        answered: Option<Answer>,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let channel = timeline.channel();
        let job = self
            .rt
            .spawn(async move { client.take_back(channel, message).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(TakeBack::Taken(text, choice))) => {
                        this.comes_back(timeline, &text, choice, answered, cx);
                    }
                    Ok(Ok(TakeBack::TooLate)) => this.show_toast("Already sent", None, cx),
                    Ok(Ok(TakeBack::ChannelGone)) => {
                        this.show_toast("Too late: its channel isn't there any more", None, cx)
                    }
                    Ok(Err(e)) => {
                        let why = crate::errors::user_message(&e, "this device");
                        this.show_toast(format!("Couldn't take it back: {why}"), None, cx);
                    }
                    Err(e) => this.show_toast(format!("Couldn't take it back: {e}"), None, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `text`, which was taken back, is in the message box of `timeline` again, as an answer to what
    /// was `answered`. An order comes with the `choice` that it was sent with, or it's said that it
    /// doesn't: without that it could do more.
    pub(crate) fn comes_back(
        &mut self,
        timeline: Timeline,
        text: &str,
        choice: Option<AgentChoice>,
        answered: Option<Answer>,
        cx: &mut Context<Self>,
    ) {
        self.landings.words_stay(timeline);
        let order = choice.map(|choice| (choice, self.order_to(timeline.channel(), text)));
        let words = match &order {
            Some((_, Some((_, words)))) => words,
            Some((_, None)) => text,
            None => match self.composer_showing(timeline) {
                Some(ComposeTarget::Channel) => self.as_written(text),
                _ => text,
            },
        };
        let back = self.put_back_unsent(timeline, words, NOT_SENT, cx);
        self.put_back_answer(timeline, answered);
        if !back {
            // They're to copy, and in the field again once YAPP closes.
            if let Some((AgentChoice { way: Some(way), .. }, Some((agent, _)))) = &order {
                self.begun_again(timeline.channel(), &[(agent.id, *way)]);
            }
            return;
        }
        let says = match order {
            Some((choice, Some((agent, _)))) => {
                self.choice_comes_back(timeline.channel(), agent, choice, cx);
                "Not sent: back in the composer"
            }
            Some((_, None)) => {
                "Not sent: back in the composer, without what you chose for the agent"
            }
            None => "Not sent: back in the composer",
        };
        self.show_toast(says, None, cx);
    }

    /// The message taken back, or not sent, was `answered`: it is again, unless another
    /// reply was begun there meanwhile.
    pub(crate) fn put_back_answer(&mut self, timeline: Timeline, answered: Option<Answer>) {
        let Some(answer) = answered else { return };
        let showing = self.composer_showing(timeline);
        match showing.and_then(|t| self.composer_mut(t)) {
            Some(composer) => composer.reply_again(Some(answer)),
            None => (self.parked_drafts).put_back_chip(timeline, Chip::Reply(answer)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_is_offered_until_just_before_the_hold_ends_however_slow_the_save() {
        let sent = Instant::now();
        let until = sent + Duration::from_secs(5);
        let offered = offered_for(until, sent);
        assert!(offered < Duration::from_secs(5) && offered >= Duration::from_secs(4));
        // Saved slowly: the toast shows later, and goes when the hold does.
        let shown = sent + Duration::from_secs(3);
        assert!(shown + offered_for(until, shown) < until);
        assert!(offered_for(until, shown) >= Duration::from_millis(1500));
        // Saved too slowly to offer it at all.
        assert_eq!(
            offered_for(until, until - Duration::from_millis(100)),
            Duration::ZERO
        );
        assert_eq!(
            offered_for(until, until + Duration::from_secs(1)),
            Duration::ZERO
        );
    }
}
