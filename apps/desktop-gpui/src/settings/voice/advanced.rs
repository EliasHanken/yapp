//! The Advanced section, folded away until asked for: input sensitivity, automatic or
//! a threshold set on the input meter.
//!
//! Echo cancellation and the steady volume aren't offered: calls always run both (see
//! `yapp-media-livekit`'s `open_devices`), and turning them per device needs the call
//! engine's audio options passed through client-core, next to the noise suppression
//! preset that now goes that way (`CallControls`). They join this section next.

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};

use yapp_client_core::NoiseSuppression;

use super::super::SettingsPanel;
use super::caption;
use crate::icons::{Icon, icon};
use crate::segmented::{segment, segmented};
use crate::settings::find::{Findable as _, SENSITIVITY};
use crate::theme::Theme;

/// Under Advanced, folded or not, until you set the input sensitivity anew.
const LINE_DROPPED: &str =
    "Your line was set on an older scale. Set it again if you want one, under Input sensitivity.";

/// What the input sensitivity does now.
fn hint(automatic: bool, noise: NoiseSuppression) -> &'static str {
    match (automatic, noise) {
        (true, NoiseSuppression::Strong) => {
            "YAPP sends everything and turns down people further away."
        }
        (true, _) => "YAPP sends everything.",
        (false, _) => {
            "Others hear nothing while you're quieter than the line on the input meter above, \
             in calls too. Drag it, or focus it and use the arrow keys."
        }
    }
}

impl SettingsPanel {
    /// Whether you set a line of your own, as the page shows it.
    pub(super) fn has_line(&self, cx: &App) -> bool {
        let sensitivity = self.voice.sensitivity.as_ref();
        sensitivity.is_some_and(|s| !s.read(cx).value().automatic)
    }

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
            .when(self.client.your_line_was_dropped(), |d| {
                d.child(
                    caption(LINE_DROPPED, &t)
                        .text_color(t.colors.warning)
                        .debug_selector(|| "voice-line-dropped".to_owned()),
                )
            })
            .when(open, |d| d.child(self.render_sensitivity(cx)))
            .into_any_element()
    }

    fn render_sensitivity(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let automatic = !self.has_line(cx);
        let hint = hint(automatic, self.client.noise_suppression());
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

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_client_core::InputSensitivity;

    use super::*;
    use crate::settings::SettingsTab;
    use crate::settings::tests::panel;

    /// Without Advanced being open: whoever had one would wonder where it went.
    #[gpui::test]
    fn a_line_set_on_the_older_scale_is_said_until_you_set_anything(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Voice);
        let said = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
            cx.run_until_parked();
            cx.debug_bounds("voice-line-dropped").is_some()
        };
        assert!(!said(cx));
        client.pretend_line_of_before();
        assert!(said(cx));
        rt.block_on(client.set_input_sensitivity(InputSensitivity::default()))
            .expect("kept");
        assert!(!said(cx));
    }

    #[test]
    fn automatic_says_what_each_level_of_noise_suppression_makes_of_it() {
        use NoiseSuppression::{Off, Standard, Strong};
        assert!(hint(true, Strong).ends_with("turns down people further away."));
        assert_eq!(hint(true, Standard), "YAPP sends everything.");
        assert_eq!(hint(true, Off), "YAPP sends everything.");
        assert!(hint(false, Strong).starts_with("Others hear nothing while"));
    }
}
