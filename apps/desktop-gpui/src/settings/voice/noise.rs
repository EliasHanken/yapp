//! The noise suppression section: Off, Standard or Strong, a line on what the chosen
//! one does, and a note when your call runs less than you chose. A headline feature,
//! so it leads with its own title rather than a small heading.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use super::super::SettingsPanel;
use super::{caption, voice_error};
use crate::icons::{Icon, icon};
use crate::noise_suppression::NoiseSuppression;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;

impl SettingsPanel {
    fn set_noise_suppression(&mut self, level: NoiseSuppression, cx: &mut Context<Self>) {
        let noise = self.voice.noise.clone();
        let job = self.rt.spawn(async move { noise.set(level).await });
        self.after_voice_change(job, voice_error, cx);
    }

    pub(super) fn render_noise(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let chosen = self.voice.noise.chosen();
        let note = fallback_note(chosen, self.voice.noise.active());
        let levels = NoiseSuppression::ALL.map(|level| {
            segment(
                SharedString::from(format!("noise-{}", name(level).to_lowercase())),
                name(level),
                level == chosen,
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_noise_suppression(level, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(Icon::NoiseSuppression, 18.0, c.accent))
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Noise suppression"),
                    ),
            )
            .child(segmented("noise-levels", "Noise suppression", &t).children(levels))
            .child(caption(explain(chosen), &t).text_color(c.ink))
            .children(note.map(|n| {
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.warning)
                    .child(n)
            }))
            .into_any_element()
    }
}

/// The level's name, as on its button.
pub(super) fn name(level: NoiseSuppression) -> &'static str {
    match level {
        NoiseSuppression::Off => "Off",
        NoiseSuppression::Standard => "Standard",
        NoiseSuppression::Strong => "Strong",
    }
}

/// One line on what `level` does.
pub(super) fn explain(level: NoiseSuppression) -> &'static str {
    match level {
        NoiseSuppression::Off => "Off: others hear everything your microphone picks up.",
        NoiseSuppression::Standard => {
            "Standard: steady noise such as fans and hum is turned down, light on your voice."
        }
        NoiseSuppression::Strong => {
            "Strong: ML noise suppression removes keyboards, voices in the room and street noise."
        }
    }
}

/// What to say when the call runs `active` rather than the `chosen` level; nothing
/// when they're the same or there's no call.
pub(super) fn fallback_note(
    chosen: NoiseSuppression,
    active: Option<NoiseSuppression>,
) -> Option<String> {
    let active = active.filter(|a| *a != chosen)?;
    Some(format!(
        "{} in this call: {} can't run with this microphone.",
        name(active),
        name(chosen)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use NoiseSuppression::*;

    #[test]
    fn each_level_says_what_it_does() {
        assert_eq!(
            NoiseSuppression::ALL.map(name),
            ["Off", "Standard", "Strong"]
        );
        assert_eq!(
            explain(Strong),
            "Strong: ML noise suppression removes keyboards, voices in the room and street noise."
        );
        assert_eq!(
            explain(Standard),
            "Standard: steady noise such as fans and hum is turned down, light on your voice."
        );
        assert_eq!(
            explain(Off),
            "Off: others hear everything your microphone picks up."
        );
    }

    #[test]
    fn a_call_running_less_than_you_chose_says_so() {
        assert_eq!(
            fallback_note(Strong, Some(Standard)).as_deref(),
            Some("Standard in this call: Strong can't run with this microphone.")
        );
        assert_eq!(
            fallback_note(Standard, Some(Off)).as_deref(),
            Some("Off in this call: Standard can't run with this microphone.")
        );
    }

    #[test]
    fn nothing_to_say_outside_a_call_or_when_it_runs_as_chosen() {
        assert_eq!(fallback_note(Strong, None), None);
        assert_eq!(fallback_note(Strong, Some(Strong)), None);
        assert_eq!(fallback_note(Off, Some(Off)), None);
    }
}
