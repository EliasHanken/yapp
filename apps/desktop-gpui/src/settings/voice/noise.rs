//! The noise suppression section: Off, Standard or Strong, a line on what the chosen
//! one does and what it costs in delay (measured: `NoiseSuppression::added_delay`), and,
//! in a call, whether it runs or what runs instead, and why. A headline feature, so it
//! leads with its own title rather than a small heading.
//!
//! The choice is client-core's ([`yapp_client_core::ClientHandle::noise_suppression`]),
//! kept on this device and applied at once to a call that is up; the page redraws on
//! `ClientEvent::NoiseSuppressionChanged`, which also says when the call falls back.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{NoiseFallback, NoiseSuppression};

use super::super::SettingsPanel;
use super::caption;
use crate::icons::{Icon, icon};
use crate::segmented::{segment, segmented};
use crate::settings::find::Findable as _;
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
        // What runs and why, read together.
        let state = self.client.noise_suppression_state();
        let status = status(
            chosen,
            state.map(|s| s.running),
            state.and_then(|s| s.fallback),
        );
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
        let has_line = self.has_line(cx);
        div()
            .findable("Noise suppression")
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
            .child(caption(explain(chosen, has_line), &t).text_color(c.text))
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

/// One line on what `level` does, and the delay it adds if any. With a line of your own
/// (input sensitivity on Manual) it's the line that keeps others out.
pub(super) fn explain(level: NoiseSuppression, has_line: bool) -> String {
    let does = match level {
        NoiseSuppression::Off => "Off: others hear everything your microphone picks up.",
        NoiseSuppression::Standard => {
            "Standard: steady noise such as fans and hum is turned down, light on your voice."
        }
        NoiseSuppression::Strong if has_line => {
            "Strong: ML noise suppression removes keyboards and street noise. With your own \
             line set, people talking around you aren't turned down."
        }
        NoiseSuppression::Strong => {
            "Strong: ML noise suppression removes keyboards and street noise. People talking \
             further away than you are turned down, not silenced."
        }
    };
    let delay = level.added_delay().as_millis();
    if delay == 0 {
        does.to_owned()
    } else {
        format!("{does} Adds about {delay} ms of delay.")
    }
}

/// Whether your level runs in your call, as one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Status {
    pub line: String,
    /// The call runs something other than you chose.
    pub fell_back: bool,
}

/// What runs in your call (`active`, `None` outside one) next to what you chose, and why
/// it's something else (`fallback`) when it is. Nothing outside a call, where nothing
/// runs, nor with it off, which the line above says.
pub(super) fn status(
    chosen: NoiseSuppression,
    active: Option<NoiseSuppression>,
    fallback: Option<NoiseFallback>,
) -> Option<Status> {
    let active = active?;
    if active == chosen {
        return (chosen != NoiseSuppression::Off).then(|| Status {
            line: format!("{}: on in this call", name(chosen)),
            fell_back: false,
        });
    }
    let (chosen, active) = (name(chosen), name(active));
    let line = match fallback {
        Some(NoiseFallback::TooSlow) => format!(
            "{chosen} couldn't keep up on this computer, using {active}. It tries again in a \
             while."
        ),
        Some(NoiseFallback::LowRateMicrophone) => format!(
            "{chosen}: unavailable with this microphone, using {active}. {chosen} needs a \
             microphone that records at 48 kHz (a Bluetooth headset in call mode doesn't)."
        ),
        Some(NoiseFallback::Unavailable) => {
            format!("{chosen} couldn't start on this computer, using {active}.")
        }
        None => format!("{chosen}: unavailable, using {active}."),
    };
    Some(Status {
        line,
        fell_back: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use NoiseSuppression::*;

    #[test]
    fn each_level_says_what_it_does_and_the_delay_it_adds() {
        assert_eq!(LEVELS.map(name), ["Off", "Standard", "Strong"]);
        assert_eq!(
            explain(Strong, false),
            "Strong: ML noise suppression removes keyboards and street noise. People talking \
             further away than you are turned down, not silenced. Adds about 30 ms of delay."
        );
        assert_eq!(
            explain(Strong, true),
            "Strong: ML noise suppression removes keyboards and street noise. With your own \
             line set, people talking around you aren't turned down. Adds about 30 ms of delay."
        );
        assert_eq!(
            explain(Standard, false),
            "Standard: steady noise such as fans and hum is turned down, light on your voice. \
             Adds about 6 ms of delay."
        );
        assert_eq!(
            explain(Off, true),
            "Off: others hear everything your microphone picks up."
        );
    }

    #[test]
    fn in_a_call_your_level_says_it_is_on() {
        assert_eq!(
            status(Strong, Some(Strong), None),
            Some(Status {
                line: "Strong: on in this call".into(),
                fell_back: false,
            })
        );
        assert_eq!(
            status(Standard, Some(Standard), None),
            Some(Status {
                line: "Standard: on in this call".into(),
                fell_back: false,
            })
        );
    }

    #[test]
    fn strong_falling_back_says_what_runs_instead_and_why() {
        let line = |fallback| status(Strong, Some(Standard), fallback).map(|s| s.line);
        assert_eq!(
            line(Some(NoiseFallback::TooSlow)).as_deref(),
            Some(
                "Strong couldn't keep up on this computer, using Standard. It tries again in \
                 a while."
            )
        );
        assert_eq!(
            line(Some(NoiseFallback::LowRateMicrophone)).as_deref(),
            Some(
                "Strong: unavailable with this microphone, using Standard. Strong needs a \
                 microphone that records at 48 kHz (a Bluetooth headset in call mode doesn't)."
            )
        );
        assert_eq!(
            line(Some(NoiseFallback::Unavailable)).as_deref(),
            Some("Strong couldn't start on this computer, using Standard.")
        );
        assert_eq!(
            status(Strong, Some(Standard), Some(NoiseFallback::TooSlow)).map(|s| s.fell_back),
            Some(true),
            "shown as a warning"
        );
        assert_eq!(
            status(Standard, Some(Off), None),
            Some(Status {
                line: "Standard: unavailable, using Off.".into(),
                fell_back: true,
            })
        );
    }

    #[test]
    fn nothing_to_say_outside_a_call_or_with_it_off() {
        assert_eq!(status(Strong, None, None), None);
        assert_eq!(status(Off, None, None), None);
        assert_eq!(status(Off, Some(Off), None), None);
    }
}
