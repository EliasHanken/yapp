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
    /// Beside the icon, where there's room.
    pub words: Option<&'static str>,
    /// Whether a press can do something yet.
    pub ready: bool,
    pub tip: Tip,
}

impl CallButton {
    fn new(glyph: Icon, name: &'static str, hint: impl Into<SharedString>, look: Look) -> Self {
        CallButton {
            glyph,
            name,
            hint: hint.into(),
            look,
            words: None,
            ready: true,
            tip: Tip::Tooltip,
        }
    }

    /// Not to be used until the call is `connected`, which `why` says: it has its place from
    /// the start, so nothing slides under a press when the call comes up.
    fn once(self, connected: bool, why: &'static str) -> Self {
        match connected {
            true => self,
            false => CallButton {
                hint: why.into(),
                ready: false,
                ..self
            },
        }
    }

    pub fn words(self, words: Option<&'static str>) -> Self {
        CallButton { words, ..self }
    }

    pub fn tip(self, tip: Tip) -> Self {
        CallButton { tip, ..self }
    }

    /// Made, with `keys` in its tooltip; add `.on_click`.
    pub fn build(self, id: impl Into<ElementId>, keys: Option<&str>, t: &Theme) -> Stateful<Div> {
        let button = IconButton::new(id, self.glyph, self.name)
            .hint(self.hint)
            .look(self.look)
            .ring_outside();
        let button = match self.ready {
            true => button,
            false => button.not_yet(),
        };
        let button = match keys {
            Some(keys) => button.shortcut(keys.to_owned()),
            None => button,
        };
        let button = match self.tip {
            Tip::Tooltip => button,
            Tip::InPanel => button.no_tooltip(),
        };
        match self.words {
            Some(words) => button.words(words),
            None => button,
        }
        .build(t)
    }
}

/// Where a button says what a press does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tip {
    Tooltip,
    /// Over its quick settings, which open as the pointer rests on it (`call_menu.rs`).
    InPanel,
}

/// What keeps you unheard besides your own mute and deafen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unheard {
    /// Why, in whole sentences.
    pub why: String,
    /// It mutes you as well (a moderator, or your role), so your own mute says no more.
    pub mutes_you: bool,
}

/// What a press on your microphone does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MicrophonePress {
    Mute,
    Unmute,
    /// Hear the call and be heard again.
    UnmuteAndHear,
    /// Hear the call again, muted.
    HearMuted,
    Nothing,
}

/// While something else keeps you `unheard`, a press never opens the microphone: it would be
/// live the moment that's over, without you seeing it.
pub(crate) fn press_microphone(choice: VoiceChoice, unheard: bool) -> MicrophonePress {
    match (unheard, choice.self_deaf, choice.self_mute) {
        (_, false, false) => MicrophonePress::Mute,
        (false, false, true) => MicrophonePress::Unmute,
        (false, true, _) => MicrophonePress::UnmuteAndHear,
        (true, true, _) => MicrophonePress::HearMuted,
        (true, false, true) => MicrophonePress::Nothing,
    }
}

/// Your microphone. Deafened, nobody hears you either, so it's cut off too.
pub(crate) fn microphone(choice: VoiceChoice, unheard: Option<&Unheard>) -> CallButton {
    let cut_off = |hint: SharedString| CallButton::new(Icon::Muted, "Mute", hint, Look::CutOff);
    let press = press_microphone(choice, unheard.is_some());
    let Some(Unheard { why, mutes_you }) = unheard else {
        return match press {
            MicrophonePress::Mute => CallButton::new(Icon::Mic, "Mute", "Mute", Look::Rest),
            MicrophonePress::UnmuteAndHear => cut_off("Unmute, and hear people again".into()),
            _ => cut_off("Unmute".into()),
        };
    };
    cut_off(match press {
        MicrophonePress::Mute => format!("{why} Press to stay muted.").into(),
        MicrophonePress::HearMuted => {
            format!("You're deafened. {why} Press to hear people again and stay muted.").into()
        }
        _ if *mutes_you => why.clone().into(),
        _ => format!("You're muted. {why}").into(),
    })
}

/// Your headphones: whether you hear the call. `heard` is whether people hear you too once
/// you're not deafened.
pub(crate) fn headphones(deaf: bool, heard: bool) -> CallButton {
    let hint = match (deaf, heard) {
        (false, _) => return CallButton::new(Icon::Listening, "Deafen", "Deafen", Look::Rest),
        (true, true) => "Hear people again, and be heard",
        (true, false) => "Hear people again",
    };
    CallButton::new(Icon::Deafen, "Deafen", hint, Look::CutOff)
}

/// Your camera. No line through it at rest: a line means muted or deafened.
pub(crate) fn camera(camera: &YourCamera, connected: bool) -> CallButton {
    let button = |glyph, hint: &'static str, look| CallButton::new(glyph, "Camera", hint, look);
    match camera {
        YourCamera::Off | YourCamera::Stopped(_) => {
            button(Icon::Camera, "Turn on camera", Look::Rest).once(
                connected,
                "You can turn your camera on once the call is connected",
            )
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
pub(crate) fn screen(share: &ScreenShare, connected: bool) -> CallButton {
    const NAME: &str = "Share your screen";
    let button = |glyph, hint: &'static str, look| CallButton::new(glyph, NAME, hint, look);
    match share {
        ScreenShare::Off | ScreenShare::Stopped(_) => button(Icon::Share, NAME, Look::Rest).once(
            connected,
            "You can share your screen once the call is connected",
        ),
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
    }

    #[test]
    fn unheard_the_microphone_says_whether_youre_muted_too_and_a_press_never_opens_it() {
        let because = |why: &str, mutes_you| Unheard {
            why: why.into(),
            mutes_you,
        };
        let lost = because("Your microphone is coming back.", false);
        let held = because("Muted by a moderator.", true);
        let deafened = "You're deafened. Your microphone is coming back. \
            Press to hear people again and stay muted.";
        for (mute, deaf, unheard, hint, press) in [
            (
                false,
                false,
                &lost,
                "Your microphone is coming back. Press to stay muted.",
                MicrophonePress::Mute,
            ),
            (
                true,
                false,
                &lost,
                "You're muted. Your microphone is coming back.",
                MicrophonePress::Nothing,
            ),
            (false, true, &lost, deafened, MicrophonePress::HearMuted),
            (true, true, &lost, deafened, MicrophonePress::HearMuted),
            (
                true,
                false,
                &held,
                "Muted by a moderator.",
                MicrophonePress::Nothing,
            ),
        ] {
            let choice = choice(mute, deaf);
            let button = microphone(choice, Some(unheard));
            assert_eq!((button.glyph, button.look), (Icon::Muted, Look::CutOff));
            assert_eq!(button.hint, hint);
            assert_eq!(press_microphone(choice, true), press);
        }
    }

    #[test]
    fn the_headphones_promise_to_be_heard_only_when_you_will_be() {
        assert_eq!(
            headphones(true, true).hint,
            "Hear people again, and be heard"
        );
        assert_eq!(headphones(true, false).hint, "Hear people again");
        assert_eq!(headphones(false, false).hint, "Deafen");
    }

    #[test]
    fn what_you_send_goes_from_rest_over_an_outline_to_a_fill_and_back() {
        let target = ShareTarget::Screen(1);
        let steps = [
            [
                camera(&YourCamera::Off, true),
                screen(&ScreenShare::Off, true),
                terminal(&YourTerminal::Off),
            ],
            [
                camera(&YourCamera::Starting, true),
                screen(&ScreenShare::Starting(target), true),
                terminal(&YourTerminal::Starting),
            ],
            [
                camera(&YourCamera::On, true),
                screen(&ScreenShare::On(target), true),
                terminal(&YourTerminal::On { watchers: vec![] }),
            ],
            [
                camera(&YourCamera::Stopping, true),
                screen(&ScreenShare::Stopping, true),
                terminal(&YourTerminal::Stopping),
            ],
            [
                camera(&YourCamera::Stopped(CameraStop::You), true),
                screen(&ScreenShare::Stopped(ShareStop::You), true),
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

    #[test]
    fn before_the_call_is_connected_a_button_keeps_its_name_and_says_what_it_waits_for() {
        let off = (YourCamera::Off, ScreenShare::Off);
        for (early, ready) in [
            (camera(&off.0, false), camera(&off.0, true)),
            (screen(&off.1, false), screen(&off.1, true)),
        ] {
            assert_eq!((early.name, early.glyph), (ready.name, ready.glyph));
            assert!(!early.ready && ready.ready);
            assert!(early.hint.ends_with("once the call is connected"));
        }
        // What's on is never held up by it.
        assert!(camera(&YourCamera::On, false).ready);
        assert!(screen(&ScreenShare::On(ShareTarget::Screen(1)), false).ready);
    }
}
