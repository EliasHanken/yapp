//! The sound of your share, in the "You're sharing" bar: whose sound it is, whether it goes
//! along, and one press to start or stop just that. Every share starts without it, unless
//! you turned the same switch on in the app's own picker, for that share alone. A window
//! whose sound can't be shared says so in its place. Nothing shows where no share can have
//! any: on Linux, and on a Windows too old ([`no_sound_here`]).

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{OwnShareSound, ScreenShare, ShareSoundState, ShareTarget, SoundOf};

use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// The switch, and what there is to know about the sound now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SoundSwitch {
    /// Whose sound it is.
    pub what: String,
    /// Whether you have it on: pressing it turns it the other way.
    pub on: bool,
    /// How it stands, in a word.
    pub state: &'static str,
    /// Under the bar.
    pub note: Option<String>,
}

impl SoundSwitch {
    /// Its row in a menu, where a tick is what you chose: how it stands, too, when it's on
    /// and nothing is sent.
    pub(crate) fn in_menu(&self) -> String {
        match (self.on, self.state) {
            (true, "on") | (false, _) => self.what.clone(),
            (true, state) => format!("{}: {state}", self.what),
        }
    }
}

/// The switch for `sound`.
pub(crate) fn sound_switch(sound: &OwnShareSound) -> SoundSwitch {
    let what = match &sound.of {
        SoundOf::App(Some(name)) => format!("Sound of {name}"),
        SoundOf::App(None) => "The app's sound".to_owned(),
        SoundOf::Computer => "Sound of this computer".to_owned(),
    };
    let (on, state, note) = match &sound.state {
        ShareSoundState::Off => {
            let would = format!(
                "With it on, everything {}",
                goes_along(&sound.of, std::env::consts::OS)
            );
            (false, "off", Some(would))
        }
        ShareSoundState::Starting | ShareSoundState::On => {
            let state = match sound.state {
                ShareSoundState::On => "on",
                _ => "starting…",
            };
            let does = format!("Everything {}", goes_along(&sound.of, std::env::consts::OS));
            (true, state, Some(does))
        }
        ShareSoundState::NotAllowed => (
            true,
            "waiting",
            Some(
                "The sound isn't sent while you can't speak here. It comes back when you can."
                    .into(),
            ),
        ),
        ShareSoundState::Failed(why) => (
            false,
            "off",
            Some(format!("Couldn't share the sound: {why}")),
        ),
    };
    SoundSwitch {
        what,
        on,
        state,
        note,
    }
}

/// In place of the switch: YAPP's own window, one macOS doesn't name (before 15.2), or on
/// Windows one of a program that would bring the call along. Whole screens always have a
/// sound.
const WITHOUT: &str = "This window's sound can't be shared";

/// Why the sound of what you share can't go along on this device, `os`
/// (`std::env::consts::OS`).
pub(crate) fn no_sound_here(os: &str) -> &'static str {
    match os {
        "windows" => "Its sound can't go along: that needs Windows 10 version 2004 or later.",
        "linux" => "Its sound can't go along on Linux yet.",
        _ => "Its sound can't go along here.",
    }
}

/// What a whole screen's sound leaves out on `os`. Windows leaves out what YAPP started with
/// it: a browser that a link here opened, say. macOS leaves out YAPP's own program alone, and
/// a game's window is another.
pub(crate) fn but_ours(os: &str) -> &'static str {
    match os {
        "windows" => "except YAPP and what you opened from it",
        _ => "except YAPP (its game windows are heard)",
    }
}

/// The switch in the app's own picker, before the share: what it says of `target`, picked
/// there, on `os`.
pub(crate) fn sound_before(target: ShareTarget, os: &str) -> String {
    match target {
        ShareTarget::Screen(_) => format!("Everything this computer plays, {}", but_ours(os)),
        ShareTarget::Window(_) | ShareTarget::SystemPicker => {
            "Everything its app plays, from its other windows too".to_owned()
        }
    }
}

/// What to say in place of the switch: `sound` is that of `share`, and `possible` whether any
/// can be shared here.
pub(crate) fn without_sound(
    possible: bool,
    share: &ScreenShare,
    sound: Option<&OwnShareSound>,
) -> Option<&'static str> {
    let on = matches!(share, ScreenShare::On(_));
    (possible && on && sound.is_none()).then_some(WITHOUT)
}

/// What others hear with it on, which may be more than you think: "Everything …".
fn goes_along(of: &SoundOf, os: &str) -> String {
    let all = match of {
        SoundOf::App(name) => {
            let app = name.as_deref().unwrap_or("the app");
            format!("{app} plays is shared, from its other windows too.")
        }
        SoundOf::Computer => format!("this computer plays is shared, {}.", but_ours(os)),
    };
    format!("{all} Use headphones, or others may hear it twice.")
}

impl Shell {
    /// The switch was pressed: `on` from now on, or off.
    pub(crate) fn turn_share_sound(&mut self, on: bool, cx: &mut Context<Self>) {
        self.client.send_share_sound(on);
        cx.notify();
    }

    /// The switch in the bar.
    pub(crate) fn render_sound_switch(
        &self,
        switch: &SoundSwitch,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let on = switch.on;
        let (picture, colour) = match on {
            true => (Icon::Voice, c.accent),
            false => (Icon::Silent, c.muted),
        };
        div()
            .id("sharing-sound")
            .debug_selector(|| "sharing-sound".into())
            .role(Role::CheckBox)
            .aria_label(switch.what.clone())
            .when_some(switch.note.clone(), |s, note| s.aria_description(note))
            .aria_toggled(match on {
                true => gpui::Toggled::True,
                false => gpui::Toggled::False,
            })
            .map(reachable)
            // Gives way to a long name before the button that stops the share does.
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .px(Theme::space(2))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(c.line)
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.turn_share_sound(!on, cx)))
            .child(icon(picture, 14.0, colour))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(format!("{}: {}", switch.what, switch.state)),
            )
    }

    /// That there is no switch, and why.
    pub(crate) fn render_without_sound(&self, why: &'static str) -> impl IntoElement + use<> {
        div()
            .id("sharing-without-sound")
            .role(Role::Label)
            .aria_label(why)
            .min_w_0()
            .truncate()
            .text_color(self.theme.colors.muted)
            .child(why)
    }

    /// What there is to know about the sound, under the bar's line.
    pub(crate) fn render_sound_note(&self, note: String) -> impl IntoElement + use<> {
        div()
            .id("sharing-sound-note")
            .role(Role::Status)
            .aria_label(note.clone())
            .text_size(px(self.theme.size.caption))
            .text_color(self.theme.colors.muted)
            .child(note)
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn switch(of: SoundOf, state: ShareSoundState) -> SoundSwitch {
        sound_switch(&OwnShareSound { of, state })
    }

    fn films() -> SoundOf {
        SoundOf::App(Some("Films".into()))
    }

    #[test]
    fn the_switch_names_whose_sound_it_is_and_what_goes_along_before_its_on() {
        let of = |of| switch(of, ShareSoundState::Off);
        assert_eq!(
            of(films()),
            SoundSwitch {
                what: "Sound of Films".into(),
                on: false,
                state: "off",
                note: Some(
                    "With it on, everything Films plays is shared, from its other windows too. \
                     Use headphones, or others may hear it twice."
                        .into()
                ),
            }
        );
        assert_eq!(of(SoundOf::App(None)).what, "The app's sound");
        assert_eq!(of(SoundOf::Computer).what, "Sound of this computer");
    }

    #[test]
    fn a_share_that_cant_have_sound_says_so_where_others_can() {
        let on = ScreenShare::On(ShareTarget::Window(7));
        let sound = OwnShareSound {
            of: films(),
            state: ShareSoundState::Off,
        };
        assert_eq!(without_sound(true, &on, None), Some(WITHOUT));
        assert_eq!(without_sound(true, &on, Some(&sound)), None, "the switch");
        assert_eq!(without_sound(false, &on, None), None, "no share has any");
        assert_eq!(without_sound(true, &ScreenShare::Off, None), None);
        assert_eq!(without_sound(true, &ScreenShare::Stopping, None), None);
    }

    #[test]
    fn with_it_on_you_read_all_that_others_hear() {
        let on = switch(films(), ShareSoundState::On);
        assert!(on.on);
        assert_eq!(
            on.note.as_deref(),
            Some(
                "Everything Films plays is shared, from its other windows too. Use headphones, \
                 or others may hear it twice."
            )
        );
        let unnamed = switch(SoundOf::App(None), ShareSoundState::On)
            .note
            .unwrap();
        assert!(unnamed.starts_with("Everything the app plays"), "{unnamed}");
        let all = switch(SoundOf::Computer, ShareSoundState::On).note.unwrap();
        assert!(all.contains("except YAPP"), "{all}");
    }

    #[test]
    fn a_whole_screens_sound_says_what_it_leaves_out_on_each_system() {
        for (os, left_out) in [
            ("windows", "except YAPP and what you opened from it"),
            ("macos", "except YAPP (its game windows are heard)"),
        ] {
            let before = sound_before(ShareTarget::Screen(1), os);
            assert_eq!(
                before,
                format!("Everything this computer plays, {left_out}")
            );
            let on = goes_along(&SoundOf::Computer, os);
            let said = format!("this computer plays is shared, {left_out}. ");
            assert!(on.starts_with(&said), "{on}");
        }
    }

    #[test]
    fn it_never_says_on_while_nothing_is_sent() {
        let starting = switch(films(), ShareSoundState::Starting);
        assert_eq!((starting.on, starting.state), (true, "starting…"));
        let muted = switch(films(), ShareSoundState::NotAllowed);
        assert_eq!((muted.on, muted.state), (true, "waiting"));
        assert!(muted.note.unwrap().contains("can't speak here"));
        let failed = switch(films(), ShareSoundState::Failed("it's gone".into()));
        assert_eq!((failed.on, failed.state), (false, "off"));
        let why = failed.note.unwrap();
        assert_eq!(why, "Couldn't share the sound: it's gone");
    }
}
