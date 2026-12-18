//! Messages on this device (beta slice 9): how long a message waits before it goes,
//! so it can be taken back (Undo Send).

use gpui::{
    Context, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::UndoSend;

use super::SettingsPanel;
use crate::errors;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::section_label::section_label;

/// What each choice is called here, and what it does.
pub(crate) fn choice_text(choice: UndoSend) -> (&'static str, &'static str) {
    match choice {
        UndoSend::Off => ("Off", "Messages go as soon as you send them."),
        UndoSend::Seconds5 => (
            "5 seconds",
            "Messages wait 5 seconds before they go, and Undo takes one back.",
        ),
        UndoSend::Seconds10 => (
            "10 seconds",
            "Messages wait 10 seconds before they go, and Undo takes one back.",
        ),
    }
}

impl SettingsPanel {
    fn choose_undo_send(&mut self, choice: UndoSend, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_undo_send(choice).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.undo_send_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "this device")),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_messages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let current = self.client.undo_send();
        let choices = UndoSend::ALL.map(|choice| {
            let (label, _) = choice_text(choice);
            segment(
                gpui::SharedString::from(format!("undo-send-{label}")),
                label,
                choice == current,
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose_undo_send(choice, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Undo Send", &t))
            .child(
                div()
                    .max_w(px(360.0))
                    .child(segmented("undo-send", "Undo Send", &t).children(choices)),
            )
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(format!(
                        "{} Files and GIFs go at once. Kept on this device only.",
                        choice_text(current).1
                    )),
            )
            .children(self.undo_send_result.clone().map(|e| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
    }
}
