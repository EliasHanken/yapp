//! Messages on this device (beta slice 9): how long a message waits before it goes,
//! so it can be taken back (Undo Send). A sample message on top shows how yours go.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, UndoSend};

use super::check::Check;
use super::{SettingsPanel, choice_card, helper_text, preview_frame};
use crate::avatar::avatar_in;
use crate::errors;
use crate::segmented::{segment, segmented};
use crate::settings::find::Findable as _;
use crate::theme::Theme;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;

/// The switch for `:)` and its kin.
pub(super) const SHORT_EMOJI: &str = "Turn :) into emoji";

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

/// What the sample message says under it with `choice`: how your messages go.
fn sample_status(choice: UndoSend) -> &'static str {
    match choice {
        UndoSend::Off => "Sent at once",
        UndoSend::Seconds5 => "Sending in 5 s · Undo",
        UndoSend::Seconds10 => "Sending in 10 s · Undo",
    }
}

impl SettingsPanel {
    fn choose_undo_send(&mut self, choice: UndoSend, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.save_for_messages(async move { client.set_undo_send(choice).await }, cx);
    }

    fn choose_short_emoji(&mut self, on: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.save_for_messages(async move { client.set_short_emoji(on).await }, cx);
    }

    /// Save a choice of this page, and say so if it can't be.
    fn save_for_messages(
        &mut self,
        saving: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(saving);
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
        let me = self.client.user();
        let colour = self.client.my_colour();
        let status = sample_status(current);
        let waiting = current != UndoSend::Off;
        let sample = preview_frame("messages-preview", format!("Sample message: {status}"), &t)
            .bg(c.bg)
            .child(
                div()
                    .flex()
                    .gap(Theme::space(3))
                    .child(avatar_in(&me, None, t.layout.avatar_size, colour))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(t.size.body))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(me.display_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(t.size.body))
                                    // A message still waiting is drawn quieter until it goes.
                                    .text_color(if waiting { c.muted } else { c.text })
                                    .child("See you in the lounge at eight!"),
                            )
                            .child(
                                div()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.muted)
                                    .when(waiting, |d| d.text_color(c.accent_text))
                                    .child(status),
                            ),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(sample)
            .child(
                choice_card(&t)
                    .findable("Undo Send")
                    .child(section_label("Undo Send", &t))
                    .child(
                        div()
                            .max_w(px(360.0))
                            .child(segmented("undo-send", "Undo Send", &t).children(choices)),
                    )
                    .child(helper_text(
                        format!(
                            "{} Files and GIFs go at once. Kept on this device only.",
                            choice_text(current).1
                        ),
                        &t,
                    )),
            )
            .child(
                choice_card(&t)
                    .findable(SHORT_EMOJI)
                    .child(section_label("Emoji", &t))
                    .child(self.check_row(
                        Check {
                            id: "short-emoji",
                            label: SHORT_EMOJI,
                            detail: "<3 becomes a heart when you press Space or send. \
                                     Backspace right after gives back what you typed.",
                            checked: self.client.short_emoji(),
                            enabled: true,
                        },
                        |this, on, cx| this.choose_short_emoji(on, cx),
                        cx,
                    )),
            )
            .children(
                self.undo_send_result
                    .clone()
                    .map(|e| problem(e, &t).text_size(px(t.size.small))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_message_says_how_it_goes() {
        assert_eq!(sample_status(UndoSend::Off), "Sent at once");
        assert_eq!(sample_status(UndoSend::Seconds5), "Sending in 5 s · Undo");
        assert_eq!(sample_status(UndoSend::Seconds10), "Sending in 10 s · Undo");
    }
}
