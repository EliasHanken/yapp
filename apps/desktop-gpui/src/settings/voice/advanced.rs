//! The Advanced section, folded away until asked for: input sensitivity, automatic or
//! a threshold set on the input meter.
//!
//! Echo cancellation and the steady volume aren't offered: calls always run both (see
//! `yapp-media-livekit`'s `open_devices`), and turning them per device needs the call
//! engine's audio options passed through client-core, next to the noise suppression
//! preset that now goes that way (`CallControls`). They join this section next.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};

use super::super::SettingsPanel;
use super::caption;
use crate::icons::{Icon, icon};
use crate::segmented::{segment, segmented};
use crate::settings::find::{Findable as _, SENSITIVITY};
use crate::theme::Theme;

impl SettingsPanel {
    fn set_sensitivity_automatic(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if let Some(sensitivity) = &self.voice.sensitivity {
            sensitivity.update(cx, |s, cx| s.set_automatic(automatic, cx));
        }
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
            .focusable()
            .tab_stop(true)
            .flex()
            .items_center()
            .gap(px(6.0))
            .py(px(4.0))
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .text_color(c.muted)
            .hover(|s| s.text_color(c.text))
            .focus_visible(|s| s.text_color(c.text).underline())
            .on_click(cx.listener(|this, _, _, cx| {
                this.voice.advanced_open = !this.voice.advanced_open;
                cx.notify();
            }))
            .child(icon(
                if open { Icon::Unfold } else { Icon::Disclose },
                14.0,
                c.muted,
            ))
            .child(crate::ui::section_label::section_label("Advanced", &t));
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
        let automatic = self
            .voice
            .sensitivity
            .as_ref()
            .is_none_or(|s| s.read(cx).value().automatic);
        let hint = if automatic {
            "Everything you say is sent, however softly you say it."
        } else {
            "Others hear nothing while you're quieter than the line on the input meter above, \
             in calls too. Drag it, or focus it and use the arrow keys."
        };
        div()
            .findable(SENSITIVITY)
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(div().child(SENSITIVITY))
            .child(
                segmented("sensitivity", SENSITIVITY, &t)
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
