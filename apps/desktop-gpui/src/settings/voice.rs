//! Voice settings for this device (M2a slice 4): open mic or push-to-talk, and the
//! push-to-talk key, set by pressing it.

use gpui::{
    Context, IntoElement, KeyDownEvent, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use yapp_client_core::VoiceInput;

use super::SettingsPanel;
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::push_to_talk::key_label;
use crate::theme::Theme;

impl SettingsPanel {
    fn set_voice_input(&mut self, input: VoiceInput, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_voice_input(input).await });
        self.after_voice_change(job, cx);
    }

    /// While waiting for the push-to-talk key: take the next key pressed (Escape
    /// cancels), so it doesn't reach the rest of the window.
    pub(super) fn capture_talk_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.capturing_talk_key {
            return;
        }
        cx.stop_propagation();
        self.capturing_talk_key = false;
        let key = ev.keystroke.key.clone();
        if key == "escape" {
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_push_to_talk_key(Some(&key)).await });
        self.after_voice_change(job, cx);
    }

    fn after_voice_change(
        &mut self,
        job: tokio::task::JoinHandle<Result<(), yapp_client_core::ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "this device")),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                cx.notify();
            });
        }));
    }

    pub(super) fn render_voice(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let input = self.client.voice_input();
        let modes = div()
            .flex()
            .gap(Theme::space(2))
            .child(
                form::choice_card(
                    "voice-open",
                    Icon::Mic,
                    "Open mic",
                    "Others hear you whenever you aren't muted.".into(),
                    input == VoiceInput::Open,
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.set_voice_input(VoiceInput::Open, cx))),
            )
            .child(
                form::choice_card(
                    "voice-ptt",
                    Icon::Muted,
                    "Push to talk",
                    "Others hear you only while you hold a key.".into(),
                    input == VoiceInput::PushToTalk,
                    &t,
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.set_voice_input(VoiceInput::PushToTalk, cx)),
                ),
            );
        let key = match (self.capturing_talk_key, self.client.push_to_talk_key()) {
            (true, _) => "Press a key… (Escape cancels)".to_owned(),
            (false, Some(key)) => key_label(&key),
            (false, None) => "Not set".to_owned(),
        };
        let key_row = div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .text_size(px(t.size.small))
            .child(div().text_color(c.ink_muted).child("Key"))
            .child(div().child(key))
            .child(
                form::link("talk-key-set", "Change", c.accent, &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.capturing_talk_key = true;
                        cx.notify();
                    },
                )),
            );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(form::section_heading("Voice on this device", &t))
            .child(modes)
            .children((input == VoiceInput::PushToTalk).then_some(key_row))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.ink_muted)
                    .child(
                        "The key works while YAPP's window is in front, and doesn't type \
                         while it's set. A key that works from any app needs system \
                         permission and comes later.",
                    ),
            )
            .children(self.voice_result.clone().map(|e| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
    }
}
