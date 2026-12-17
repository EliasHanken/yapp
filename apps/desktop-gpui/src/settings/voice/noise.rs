//! The noise suppression section: Off, Standard or Strong, a line on what the chosen
//! one does, and, in a call, whether it runs or what runs instead. A headline feature,
//! so it leads with its own title rather than a small heading.
//!
//! The choice is client-core's ([`yapp_client_core::ClientHandle::noise_suppression`]),
//! kept on this device and applied at once to a call that is up; the page redraws on
//! `ClientEvent::NoiseSuppressionChanged`, which also says when the call falls back.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::NoiseSuppression;

use super::super::SettingsPanel;
use super::caption;
use crate::icons::{Icon, icon};
use crate::segmented::{segment, segmented};
use crate::theme::Theme;

/// The levels, as the control lists them.
const LEVELS: [NoiseSuppression; 3] = [
    NoiseSuppression::Off,
    NoiseSuppression::Standard,
    NoiseSuppression::Strong,
];

impl SettingsPanel {
    pub(super) fn render_noise(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let chosen = self.client.noise_suppression();
        let status = status(chosen, self.client.noise_suppression_active());
        let levels = LEVELS.map(|level| {
            segment(
                SharedString::from(format!("noise-{}", name(level).to_lowercase())),
                name(level),
                level == chosen,
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                // Kept and applied at once; the redraw also comes with the event.
                this.client.set_noise_suppression(level);
                cx.notify();
            }))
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
            .child(caption(explain(chosen), &t).text_color(c.text))
            .children(
                status.map(|s| caption(s.line, &t).when(s.fell_back, |d| d.text_color(c.warning))),
            )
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

/// Whether your level runs in your call, as one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Status {
    pub line: String,
    /// The call runs something other than you chose.
    pub fell_back: bool,
}

/// What runs in your call (`active`, `None` outside one) next to what you chose. Nothing
/// outside a call, where nothing runs, nor with it off, which the line above says.
pub(super) fn status(chosen: NoiseSuppression, active: Option<NoiseSuppression>) -> Option<Status> {
    let active = active?;
    if active == chosen {
        return (chosen != NoiseSuppression::Off).then(|| Status {
            line: format!("{}: on in this call", name(chosen)),
            fell_back: false,
        });
    }
    // Strong falls back to Standard below 48 kHz capture or when frames run late.
    let why = match chosen {
        NoiseSuppression::Strong => {
            " Strong needs a microphone that records at 48 kHz (a Bluetooth headset in \
             call mode doesn't) and a computer with time to spare."
        }
        _ => "",
    };
    Some(Status {
        line: format!(
            "{}: unavailable, using {}.{why}",
            name(chosen),
            name(active)
        ),
        fell_back: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use NoiseSuppression::*;

    #[test]
    fn each_level_says_what_it_does() {
        assert_eq!(LEVELS.map(name), ["Off", "Standard", "Strong"]);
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
    fn in_a_call_your_level_says_it_is_on() {
        assert_eq!(
            status(Strong, Some(Strong)),
            Some(Status {
                line: "Strong: on in this call".into(),
                fell_back: false,
            })
        );
        assert_eq!(
            status(Standard, Some(Standard)),
            Some(Status {
                line: "Standard: on in this call".into(),
                fell_back: false,
            })
        );
    }

    #[test]
    fn strong_falling_back_says_what_runs_instead_and_why() {
        assert_eq!(
            status(Strong, Some(Standard)),
            Some(Status {
                line: "Strong: unavailable, using Standard. Strong needs a microphone that \
                       records at 48 kHz (a Bluetooth headset in call mode doesn't) and a \
                       computer with time to spare."
                    .into(),
                fell_back: true,
            })
        );
        assert_eq!(
            status(Standard, Some(Off)),
            Some(Status {
                line: "Standard: unavailable, using Off.".into(),
                fell_back: true,
            })
        );
    }

    #[test]
    fn nothing_to_say_outside_a_call_or_with_it_off() {
        assert_eq!(status(Strong, None), None);
        assert_eq!(status(Off, None), None);
        assert_eq!(status(Off, Some(Off)), None);
    }
}
