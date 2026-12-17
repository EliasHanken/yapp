//! "Also send to #channel" under a thread's composer (ADR-0015): the reply goes to the
//! thread and the channel as one message. Unchecked each time the thread opens and after
//! each send, so a reply reaches the channel only when asked for. Offered only by a
//! server that takes it (`threads.also.v1`), and not while the reply quotes one only in
//! the thread, which the channel can't show.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::{MessageView, Timeline};

use crate::composer::ComposeTarget;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::check_box::check_box;
use crate::ui::focus::reachable;

/// The checkbox's state for the open thread.
#[derive(Debug, Default)]
pub(crate) struct AlsoSend {
    checked: bool,
}

impl AlsoSend {
    pub(crate) fn checked(&self) -> bool {
        self.checked
    }

    pub(crate) fn toggle(&mut self) {
        self.checked = !self.checked;
    }

    /// Whether the reply being sent goes to the channel too: checked, and quoting
    /// nothing the channel can't show.
    pub(crate) fn wanted(&self, quote_in_channel: bool) -> bool {
        self.checked && quote_in_channel
    }

    /// The reply went: the box clears for the next one. Not before, so a send that
    /// fails keeps it with the draft.
    pub(crate) fn sent(&mut self) {
        self.checked = false;
    }
}

/// Whether `row` shows in its channel: a channel message, or a thread reply also sent
/// there.
pub(crate) fn shows_in_channel(row: &MessageView) -> bool {
    row.thread_root.is_none() || row.seq.is_some()
}

impl Shell {
    /// Whether what `target`'s composer quotes (if anything) shows in the channel.
    fn quote_in_channel(&self, target: ComposeTarget) -> bool {
        match self.composer(target).and_then(|c| c.replying_to()) {
            None => true,
            Some(quoted) => (self.client.message(quoted.id).ok().flatten())
                .is_some_and(|row| shows_in_channel(&row)),
        }
    }

    /// Whether the reply `target` is sending goes to the channel too.
    pub(crate) fn also_send_wanted(&self, target: ComposeTarget) -> bool {
        target == ComposeTarget::Thread
            && self.client.server_takes_also_in_channel()
            && (self.thread.as_ref())
                .is_some_and(|panel| panel.also.wanted(self.quote_in_channel(target)))
    }

    /// A reply from `timeline` was sent (or queued): its box clears, if it's open.
    pub(crate) fn also_send_done(&mut self, timeline: Timeline) {
        if let Some(panel) = self.thread.as_mut()
            && panel.timeline() == timeline
        {
            panel.also.sent();
        }
    }

    /// The checkbox under the thread's composer, if it's offered now.
    pub(crate) fn render_also_send(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.thread.as_ref()?;
        // A server without it would refuse the reply.
        if !self.client.server_takes_also_in_channel()
            || !self.quote_in_channel(ComposeTarget::Thread)
        {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let checked = panel.also.checked();
        let label = format!("Also send to {}", self.place_name(panel.channel));
        Some(
            div()
                .id("also-send")
                .role(Role::CheckBox)
                .aria_label(SharedString::from(label.clone()))
                .aria_toggled(if checked {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .map(reachable)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(px(2.0))
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                .text_color(if checked { c.text } else { c.muted })
                .hover(|s| s.text_color(c.text))
                .focus_visible(|s| s.bg(c.hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(panel) = this.thread.as_mut() {
                        panel.also.toggle();
                        cx.notify();
                    }
                }))
                .child(check_box(&t, checked))
                .child(label)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checkbox_starts_unchecked_each_time() {
        // A thread opens with a new one.
        let mut also = AlsoSend::default();
        assert!(!also.checked());
        also.toggle();
        assert!(also.checked());
        assert!(also.wanted(true), "this reply goes to the channel too");
        also.sent();
        assert!(!also.checked(), "the next one doesn't, unless asked again");
        assert!(!also.wanted(true));
    }

    /// Review of #213: a send that fails keeps its draft, and the box with it, so
    /// sending again still goes to the channel too.
    #[test]
    fn a_failed_send_keeps_the_box_ticked() {
        let mut also = AlsoSend::default();
        also.toggle();
        assert!(also.wanted(true));
        assert!(also.checked(), "not cleared until it's sent");
        assert!(also.wanted(true), "the retry goes to the channel too");
    }

    #[test]
    fn a_quote_only_in_the_thread_keeps_the_reply_there() {
        let mut also = AlsoSend::default();
        also.toggle();
        assert!(!also.wanted(false));
    }
}
