//! Appearance for this device (#149): light, dark or the system's, applied at once.

use gpui::{
    Context, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::Appearance;

use super::SettingsPanel;
use crate::appearance;
use crate::errors;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::section_label::section_label;

/// What each choice is called here, and what it does.
fn choice_text(choice: Appearance) -> (&'static str, &'static str) {
    match choice {
        Appearance::System => (
            "System",
            "Light or dark as your computer is set, changing when it does.",
        ),
        Appearance::Light => ("Light", "Always light, whatever your computer is set to."),
        Appearance::Dark => ("Dark", "Always dark, whatever your computer is set to."),
    }
}

impl SettingsPanel {
    /// Show `choice` everywhere now, and keep it for this device.
    fn choose_appearance(&mut self, choice: Appearance, cx: &mut Context<Self>) {
        // First the look, so the change is immediate; the shell re-themes this panel.
        appearance::choose(choice, cx);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_appearance(choice).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.appearance_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "this device")),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                cx.notify();
            });
        }));
    }

    pub(super) fn render_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let current = appearance::chosen(cx);
        let choices = Appearance::ALL.map(|choice| {
            let (label, _) = choice_text(choice);
            segment(
                gpui::SharedString::from(format!("appearance-{label}")),
                label,
                choice == current,
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose_appearance(choice, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Theme", &t))
            .child(
                div()
                    .max_w(px(360.0))
                    .child(segmented("appearance", "Theme", &t).children(choices)),
            )
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(format!(
                        "{} Kept on this device only.",
                        choice_text(current).1
                    )),
            )
            .children(self.appearance_result.clone().map(|e| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
    }
}
