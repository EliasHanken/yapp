//! What the buttons of your call say, as plain decisions: for each, from how things are,
//! its icon, its [`Look`], and what a press does now. The call's controls, the voice bar
//! and the small call card draw the same ones, so they never disagree.
//!
//! A button keeps its name ("Camera"), so it's found again by it; what a press does now is
//! its hint, which the tooltip shows and a screen reader reads after the name.

use gpui::{Div, ElementId, SharedString, Stateful};
use yapp_client_core::VoiceChoice;
use yapp_client_core::call::{ScreenShare, YourCamera, YourTerminal};

use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallButton {
    pub glyph: Icon,
    pub name: &'static str,
    /// What a press does now, or why it can't.
    pub hint: SharedString,
    pub look: Look,
}

impl CallButton {
    fn new(glyph: Icon, name: &'static str, hint: impl Into<SharedString>, look: Look) -> Self {
        CallButton {
            glyph,
            name,
            hint: hint.into(),
            look,
        }
    }

    /// Made, with `keys` in its tooltip; add `.on_click`.
    pub fn build(self, id: impl Into<ElementId>, keys: Option<&str>, t: &Theme) -> Stateful<Div> {
        let button = IconButton::new(id, self.glyph, self.name)
            .hint(self.hint)
            .look(self.look)
            .ring_outside();
        match keys {
            Some(keys) => button.shortcut(keys.to_owned()),
            None => button,
        }
        .build(t)
    }
}

/// Your microphone. Deafened, nobody hears you either, so it's cut off too; `unheard` is
/// what else keeps you from being heard, in words.
pub(crate) fn microphone(choice: VoiceChoice, unheard: Option<String>) -> CallButton {
    let cut_off = |hint: SharedString| CallButton::new(Icon::Muted, "Mute", hint, Look::CutOff);
    if let Some(why) = unheard {
        return cut_off(why.into());
    }
    match (choice.self_deaf, choice.self_mute) {
        (true, _) => cut_off("Unmute, and hear people again".into()),
        (false, true) => cut_off("Unmute".into()),
        (false, false) => CallButton::new(Icon::Mic, "Mute", "Mute", Look::Rest),
    }
}

/// Your headphones: whether you hear the call.
pub(crate) fn headphones(deaf: bool) -> CallButton {
    match deaf {
        true => CallButton::new(
            Icon::Deafen,
            "Deafen",
            "Hear people again, and be heard",
            Look::CutOff,
        ),
        false => CallButton::new(Icon::Listening, "Deafen", "Deafen", Look::Rest),
    }
}

/// Your camera. No line through it at rest: a line means muted or deafened.
pub(crate) fn camera(camera: &YourCamera) -> CallButton {
    let button = |glyph, hint: &'static str, look| CallButton::new(glyph, "Camera", hint, look);
    match camera {
        YourCamera::Off | YourCamera::Stopped(_) => {
            button(Icon::Camera, "Turn on camera", Look::Rest)
        }
        YourCamera::Starting => button(
            Icon::Camera,
            "Your camera is starting. Press to stop it",
            Look::OnItsWay { on: true },
        ),
        YourCamera::On => button(Icon::CameraOn, "Turn off camera", Look::Sending),
        // Others don't see you any more, but its light may still be on.
        YourCamera::Stopping => button(
            Icon::Camera,
            "Your camera is turning off…",
            Look::OnItsWay { on: false },
        ),
    }
}

/// Your screen, or a window of it.
pub(crate) fn screen(share: &ScreenShare) -> CallButton {
    const NAME: &str = "Share your screen";
    let button = |glyph, hint: &'static str, look| CallButton::new(glyph, NAME, hint, look);
    match share {
        ScreenShare::Off | ScreenShare::Stopped(_) => button(Icon::Share, NAME, Look::Rest),
        ScreenShare::Starting(_) => button(
            Icon::Share,
            "Your share is starting. Press to stop it",
            Look::OnItsWay { on: true },
        ),
        ScreenShare::On(_) => button(Icon::Sharing, "Stop sharing your screen", Look::Sending),
        ScreenShare::Stopping => button(
            Icon::Share,
            "Your share is stopping…",
            Look::OnItsWay { on: false },
        ),
    }
}

/// Your terminal.
pub(crate) fn terminal(yours: &YourTerminal) -> CallButton {
    use crate::terminal_start::LABEL as NAME;
    let button = |glyph, hint: &'static str, look| CallButton::new(glyph, NAME, hint, look);
    match yours {
        YourTerminal::Off | YourTerminal::Stopped(_) => button(Icon::Terminal, NAME, Look::Rest),
        YourTerminal::Asking => button(
            Icon::Terminal,
            "Your terminal waits for your yes. Press to not share it",
            Look::OnItsWay { on: true },
        ),
        YourTerminal::Starting => button(
            Icon::Terminal,
            "Your terminal is on its way. Press to stop it",
            Look::OnItsWay { on: true },
        ),
        YourTerminal::On { .. } => button(
            Icon::TerminalShared,
            "Stop sharing your terminal",
            Look::Sending,
        ),
        YourTerminal::Stopping => button(
            Icon::Terminal,
            "Your terminal is being cleared…",
            Look::OnItsWay { on: false },
        ),
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::{CameraStop, ShareStop, ShareTarget, TerminalStop};

    use super::*;

    fn choice(self_mute: bool, self_deaf: bool) -> VoiceChoice {
        VoiceChoice {
            self_mute,
            self_deaf,
        }
    }

    #[test]
    fn whatever_keeps_you_unheard_shows_on_the_microphone() {
        let shows = |button: CallButton| (button.glyph, button.look, button.hint.to_string());
        let open = shows(microphone(choice(false, false), None));
        assert_eq!(open, (Icon::Mic, Look::Rest, "Mute".into()));
        for (mute, deaf, hint) in [
            (true, false, "Unmute"),
            (false, true, "Unmute, and hear people again"),
            (true, true, "Unmute, and hear people again"),
        ] {
            let got = shows(microphone(choice(mute, deaf), None));
            assert_eq!(got, (Icon::Muted, Look::CutOff, hint.into()));
        }
        let held = microphone(choice(false, false), Some("Muted by a moderator".into()));
        let held = shows(held);
        assert_eq!(
            held,
            (Icon::Muted, Look::CutOff, "Muted by a moderator".into())
        );
    }

    #[test]
    fn what_you_send_goes_from_rest_over_an_outline_to_a_fill_and_back() {
        let target = ShareTarget::Screen(1);
        let steps = [
            [
                camera(&YourCamera::Off),
                screen(&ScreenShare::Off),
                terminal(&YourTerminal::Off),
            ],
            [
                camera(&YourCamera::Starting),
                screen(&ScreenShare::Starting(target)),
                terminal(&YourTerminal::Starting),
            ],
            [
                camera(&YourCamera::On),
                screen(&ScreenShare::On(target)),
                terminal(&YourTerminal::On { watchers: vec![] }),
            ],
            [
                camera(&YourCamera::Stopping),
                screen(&ScreenShare::Stopping),
                terminal(&YourTerminal::Stopping),
            ],
            [
                camera(&YourCamera::Stopped(CameraStop::You)),
                screen(&ScreenShare::Stopped(ShareStop::You)),
                terminal(&YourTerminal::Stopped(TerminalStop::You)),
            ],
        ];
        let looks = [
            Look::Rest,
            Look::OnItsWay { on: true },
            Look::Sending,
            Look::OnItsWay { on: false },
            Look::Rest,
        ];
        let rest = &steps[0];
        for (step, look) in steps.iter().zip(looks) {
            for (button, at_rest) in step.iter().zip(rest) {
                assert_eq!(button.look, look, "{button:?}");
                assert_eq!(button.name, at_rest.name, "it keeps its name");
                assert_eq!(
                    button.glyph != at_rest.glyph,
                    look == Look::Sending,
                    "solid only while it's sent: {button:?}"
                );
            }
        }
    }
}
