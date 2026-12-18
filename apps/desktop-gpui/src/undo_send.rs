//! Undo Send in the app (beta slice 9): text you send waits in the outbox for this
//! device's hold (Settings › Messages), with a "Sending" toast whose Undo (or ⌘Z) takes
//! it back and puts its text back in the composer. The toast goes a moment before the
//! hold ends, so an Undo it offers still works.

use std::rc::Rc;
use std::time::Duration;

use gpui::{Context, Window};
use yapp_client_core::TakeBack;
use yapp_client_core::cache::Timeline;
use yapp_domain::ClientMessageId;

use crate::shell::Shell;
use crate::ui::toast::OnUndo;

/// How much sooner than the hold's end the toast goes: an Undo near the end would
/// otherwise find the message already on its way.
const MARGIN: Duration = Duration::from_millis(400);

/// How long the toast offering Undo stays, for a message held `hold`.
pub(crate) fn offered_for(hold: Duration) -> Duration {
    hold.saturating_sub(MARGIN)
}

impl Shell {
    /// `message` was just sent from `timeline`, held `hold`: offer to take it back.
    pub(crate) fn offer_undo_send(
        &mut self,
        timeline: Timeline,
        message: ClientMessageId,
        hold: Duration,
        cx: &mut Context<Self>,
    ) {
        let undo: OnUndo<Self> =
            Rc::new(move |this, window, cx| this.undo_send(timeline, message, window, cx));
        self.show_toast_for("Sending", Some(undo), Some(offered_for(hold)), cx);
    }

    fn undo_send(
        &mut self,
        timeline: Timeline,
        message: ClientMessageId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.take_back(message).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(TakeBack::Taken(text))) => {
                        this.put_back_draft(timeline, &text, cx);
                        this.show_toast("Not sent: back in the composer", None, cx);
                    }
                    Ok(Ok(TakeBack::TooLate)) => this.show_toast("Already sent", None, cx),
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
    fn undo_is_offered_only_while_it_can_still_work() {
        assert!(offered_for(Duration::from_secs(5)) < Duration::from_secs(5));
        assert!(offered_for(Duration::from_secs(5)) >= Duration::from_secs(4));
        assert_eq!(offered_for(Duration::from_millis(100)), Duration::ZERO);
    }
}
