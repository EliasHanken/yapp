//! Undo Send in the app (beta slice 9): text you send waits in the outbox for this
//! device's hold (Settings › Messages), with a "Sending" toast whose Undo (or ⌘Z) takes
//! it back and puts its text back in the composer. The toast goes a moment before the
//! hold ends, timed from when the hold began, so an Undo it offers still works.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use yapp_client_core::TakeBack;
use yapp_client_core::cache::Timeline;
use yapp_domain::ClientMessageId;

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
    /// offer to, unless that's (nearly) over already.
    pub(crate) fn offer_undo_send(
        &mut self,
        timeline: Timeline,
        message: ClientMessageId,
        until: Instant,
        cx: &mut Context<Self>,
    ) {
        let offered = offered_for(until, Instant::now());
        if offered.is_zero() {
            return;
        }
        let undo: OnUndo<Self> =
            Rc::new(move |this, window, cx| this.undo_send(timeline, message, window, cx));
        self.show_toast_for("Sending", Some(undo), Some(offered), cx);
    }

    pub(crate) fn undo_send(
        &mut self,
        timeline: Timeline,
        message: ClientMessageId,
        _window: &mut Window,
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
                    Ok(Ok(TakeBack::Taken(text))) => {
                        this.put_back_draft(timeline, &text, cx);
                        this.show_toast("Not sent: back in the composer", None, cx);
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
