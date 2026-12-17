//! "Also send to #channel" under a thread's composer (ADR-0015): the reply goes to the
//! thread and the channel as one message. Unchecked each time the thread opens and after
//! each send, so a reply reaches the channel only when asked for. Not offered while the
//! reply quotes one only in the thread, which the channel can't show.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;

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
    /// nothing the channel can't show. The box clears either way.
    pub(crate) fn take(&mut self, quote_in_channel: bool) -> bool {
        std::mem::take(&mut self.checked) && quote_in_channel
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

    /// Whether the reply `target` is sending goes to the channel too; clears the box.
    pub(crate) fn take_also_send(&mut self, target: ComposeTarget) -> bool {
        if target != ComposeTarget::Thread {
            return false;
        }
        let quote_in_channel = self.quote_in_channel(target);
        self.thread
            .as_mut()
            .is_some_and(|panel| panel.also.take(quote_in_channel))
    }

    /// The checkbox under the thread's composer, if it's offered now.
    pub(crate) fn render_also_send(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.thread.as_ref()?;
        if !self.quote_in_channel(ComposeTarget::Thread) {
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
        assert!(also.take(true), "this reply goes to the channel too");
        assert!(!also.checked(), "the next one doesn't, unless asked again");
        assert!(!also.take(true));
    }

    #[test]
    fn a_quote_only_in_the_thread_keeps_the_reply_there() {
        let mut also = AlsoSend::default();
        also.toggle();
        assert!(!also.take(false));
        assert!(!also.checked(), "cleared all the same");
    }
}
