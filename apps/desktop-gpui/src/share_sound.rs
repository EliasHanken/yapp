//! The sound of your share, in the line that says you share (`one_sign.rs`): whether it goes
//! along, and one press to start or stop just that. Every share starts without it, unless
//! you turned the same switch on in the app's own picker, for that share alone. A window
//! whose sound can't be shared says so in its place. Nothing shows where no share can have
//! any: on Linux, and on a Windows too old ([`no_sound_here`]).

use std::time::Duration;

use gpui::{Context, Div, ElementId, Role, Stateful, StatefulInteractiveElement as _};
use yapp_client_core::call::{OwnShareSound, ScreenShare, ShareSoundState, ShareTarget, SoundOf};
use yapp_protocol::share::ShareSlot;

use crate::icons::Icon;
use crate::shell::Shell;
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;

/// The switch, and what there is to know about the sound now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SoundSwitch {
    /// Whose sound it is.
    pub what: String,
    /// Whether you have it on: pressing it turns it the other way.
    pub on: bool,
    /// How it stands, in a word.
    pub state: &'static str,
    /// What others hear with it on, or why they hear nothing.
    pub note: Option<String>,
    /// How it stands is beside its icon too, where that doesn't say it.
    pub words: bool,
}

impl SoundSwitch {
    /// Why nothing of it goes out though you wanted it to: in few words, and whole.
    pub(crate) fn trouble(&self) -> Option<(&'static str, String)> {
        let short = match self.state {
            "waiting" => "Its sound isn't sent",
            "failed" => "Couldn't share its sound",
            _ => return None,
        };
        Some((short, self.note.clone().unwrap_or_default()))
    }

    /// Beside its icon: only when it's not simply on or off, which the icon says.
    fn words(&self) -> Option<&'static str> {
        (!matches!(self.state, "on" | "off")).then_some(self.state)
    }

    /// The same without words beside its icon, where the tile says them.
    pub(crate) fn icon_alone(&self) -> SoundSwitch {
        SoundSwitch {
            words: false,
            ..self.clone()
        }
    }

    /// While the pointer rests on it. On, it's short; else a press may send more than you
    /// think, or something is wrong.
    fn hint(&self) -> String {
        let state = format!("{}: {}", self.what, self.state.trim_end_matches('…'));
        match &self.note {
            Some(note) if self.state != "on" => format!("{state}. {note}"),
            _ => state,
        }
    }

    /// While you share only the sound of `other`: one person has one sound, so before this
    /// one takes its place, it says so.
    fn in_place_of(mut self, other: &str) -> Self {
        if !self.on {
            let others = format!("Your sound is {other}'s now, and this takes its place.");
            self.note = Some(match self.note {
                Some(note) => format!("{others} {note}"),
                None => others,
            });
        }
        self
    }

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
            (true, state, Some(once_on(&sound.of)))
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
            "failed",
            Some(format!("Couldn't share the sound: {why}")),
        ),
    };
    SoundSwitch {
        what,
        on,
        state,
        note,
        words: true,
    }
}

/// In place of the switch: YAPP's own window, one macOS doesn't name (before 15.2), or on
/// Windows one of a program that would bring the call along.
const WITHOUT: &str = "This window's sound can't be shared";
/// Whole screens always have a sound; should one not, it isn't called a window.
const SCREEN_WITHOUT: &str = "This screen's sound can't be shared";

/// One person has one sound, so the second of two shares goes without.
pub(crate) const SECOND_IS_SILENT: &str = "The second one goes without its sound.";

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
    let ScreenShare::On(target) = share else {
        return None;
    };
    (possible && sound.is_none()).then_some(match target {
        ShareTarget::Screen(_) => SCREEN_WITHOUT,
        ShareTarget::Window(_) | ShareTarget::SystemPicker => WITHOUT,
    })
}

/// Said once it's on.
fn once_on(of: &SoundOf) -> String {
    format!("Everything {}", goes_along(of, std::env::consts::OS))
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
    /// The switch for the sound of the screen or window you share, if it has one.
    pub(crate) fn your_sound_switch(&self) -> Option<SoundSwitch> {
        let switch = sound_switch(&self.client.your_share_sound()?);
        Some(match self.client.only_sound().of() {
            Some(other) => switch.in_place_of(other.name.as_deref().unwrap_or("a program")),
            None => switch,
        })
    }

    /// The switch was pressed: `on` from now on, or off. The first time a share gets its sound
    /// you're told all that goes along; after that it's in the menu of the line and of the tile.
    pub(crate) fn turn_share_sound(&mut self, on: bool, cx: &mut Context<Self>) {
        let shown = self.your_share.switches;
        if on && self.client.share_switches(ShareSlot::First) != shown {
            // It shows something else by now, whose sound you haven't seen named.
            return cx.notify();
        }
        self.client.send_share_sound(on, shown);
        let sound = (self.client.your_share_sound())
            .filter(|_| on)
            .map(|sound| sound.of);
        // The system's picker may put another app in the same share.
        if let Some(sound) = sound.filter(|s| self.your_share.told_of_sound.as_ref() != Some(s)) {
            self.show_toast_for(once_on(&sound), None, Some(READ_IT), cx);
            self.your_share.told_of_sound = Some(sound);
        }
        cx.notify();
    }

    /// The switch, as an icon: a speaker with its waves, or crossed out.
    pub(crate) fn render_sound_switch(
        &self,
        id: impl Into<ElementId>,
        switch: &SoundSwitch,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = switch.on;
        let (glyph, look) = match (on, switch.words()) {
            (true, None) => (Icon::Voice, Look::Sending),
            (true, Some(_)) => (Icon::Voice, Look::OnItsWay { on }),
            (false, _) => (Icon::Silent, Look::Rest),
        };
        let button = IconButton::new(id, glyph, switch.what.clone())
            .hint(switch.hint())
            .look(look);
        match switch.words() {
            Some(words) if switch.words => button.words(words),
            _ => button,
        }
        .build(&self.theme)
        .role(Role::CheckBox)
        .on_click(cx.listener(move |this, _, _, cx| this.turn_share_sound(!on, cx)))
    }
}

/// Long enough to read all that goes along with a sound.
const READ_IT: Duration = Duration::from_secs(9);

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
                words: true,
            }
        );
        assert_eq!(of(SoundOf::App(None)).what, "The app's sound");
        assert_eq!(of(SoundOf::Computer).what, "Sound of this computer");
    }

    #[test]
    fn beside_a_programs_sound_it_says_that_it_takes_its_place() {
        let off = switch(films(), ShareSoundState::Off).in_place_of("Player");
        let note = off.note.expect("said before you press it");
        assert!(note.starts_with("Your sound is Player's now, and this takes its place. With"));
        let on = switch(films(), ShareSoundState::On);
        assert_eq!(on.clone().in_place_of("Player"), on, "it has by now");
    }

    #[test]
    fn a_share_that_cant_have_sound_says_so_where_others_can() {
        let on = ScreenShare::On(ShareTarget::Window(7));
        let sound = OwnShareSound {
            of: films(),
            state: ShareSoundState::Off,
        };
        assert_eq!(without_sound(true, &on, None), Some(WITHOUT));
        let screen = ScreenShare::On(ShareTarget::Screen(1));
        assert_eq!(without_sound(true, &screen, None), Some(SCREEN_WITHOUT));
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
        assert_eq!((failed.on, failed.state), (false, "failed"));
        let why = failed.note.unwrap();
        assert_eq!(why, "Couldn't share the sound: it's gone");
    }
}
