//! The Advanced section, folded away until asked for: input sensitivity, automatic or
//! a threshold set on the input meter.
//!
//! Echo cancellation and automatic gain aren't offered: calls always run both (see
//! `yapp-media-livekit`'s `open_devices`), and turning them per device needs the call
//! engine's audio options passed through client-core, which the noise suppression work
//! is changing now. They join this section once that lands.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};

use super::super::SettingsPanel;
use super::{caption, voice_error};
use crate::icons::{Icon, icon};
use crate::segmented::{segment, segmented};
use crate::theme::Theme;

impl SettingsPanel {
    fn set_sensitivity_automatic(&mut self, automatic: bool, cx: &mut Context<Self>) {
        let sensitivity = yapp_client_core::InputSensitivity {
            automatic,
            ..self.client.input_sensitivity()
        };
        if let Some(check) = &self.voice.check {
            check.update(cx, |check, cx| check.set_sensitivity(sensitivity, cx));
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_input_sensitivity(sensitivity).await });
        self.after_voice_change(job, voice_error, cx);
    }

    pub(super) fn render_advanced(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let open = self.voice.advanced_open;
        let toggle = div()
            .id("voice-advanced")
            .role(Role::Button)
            .aria_label("Advanced")
            .aria_expanded(open)
            .tab_stop(true)
            .flex()
            .items_center()
            .gap(px(6.0))
            .py(px(4.0))
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .text_color(c.ink_muted)
            .hover(|s| s.text_color(c.ink))
            .focus_visible(|s| s.text_color(c.ink).underline())
            .on_click(cx.listener(|this, _, _, cx| {
                this.voice.advanced_open = !this.voice.advanced_open;
                cx.notify();
            }))
            .child(icon(
                if open { Icon::Unfold } else { Icon::Disclose },
                14.0,
                c.ink_muted,
            ))
            .child(crate::form::section_heading("Advanced", &t));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(toggle)
            .when(open, |d| d.child(self.render_sensitivity(cx)))
            .into_any_element()
    }

    fn render_sensitivity(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let automatic = self.client.input_sensitivity().automatic;
        let hint = if automatic {
            "YAPP decides when you're speaking."
        } else {
            "Set the line on the input meter above: drag it, or focus it and use the arrow \
             keys."
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(div().child("Input sensitivity"))
            .child(
                segmented("sensitivity", "Input sensitivity", &t)
                    .child(
                        segment("sensitivity-auto", "Automatic", automatic, &t).on_click(
                            cx.listener(|this, _, _, cx| this.set_sensitivity_automatic(true, cx)),
                        ),
                    )
                    .child(
                        segment("sensitivity-manual", "Manual", !automatic, &t).on_click(
                            cx.listener(|this, _, _, cx| this.set_sensitivity_automatic(false, cx)),
                        ),
                    ),
            )
            .child(caption(hint, &t))
    }
}
