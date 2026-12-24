//! The sound of your share, in the "You're sharing" bar: whose sound it is, whether it goes
//! along, and one press to start or stop just that. Every share starts without it. Nothing
//! shows for a share that can't have any, as none can in a release yet
//! (`docs/plans/2026-12-22-share-sound.md`).

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{OwnShareSound, ShareSoundState, SoundOf};

use crate::icons::{Icon, icon};
use crate::lifecycle::PutAway;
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

/// The switch for `sound`, which `ended` by itself if that says why.
pub(crate) fn sound_switch(sound: &OwnShareSound, ended: Option<&str>) -> SoundSwitch {
    let what = match &sound.of {
        SoundOf::App(Some(name)) => format!("Sound of {name}"),
        SoundOf::App(None) => "The app's sound".to_owned(),
        SoundOf::Computer => "Sound of this computer".to_owned(),
    };
    let (on, state, note) = match &sound.state {
        ShareSoundState::Off => {
            let would = format!("With it on, everything {}", goes_along(&sound.of));
            let note = match ended {
                Some(why) => format!("{why} {would}"),
                None => would,
            };
            (false, "off", Some(note))
        }
        ShareSoundState::Starting | ShareSoundState::On => {
            let state = match sound.state {
                ShareSoundState::On => "on",
                _ => "starting…",
            };
            let does = format!("Everything {}", goes_along(&sound.of));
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

/// What others hear with it on, which may be more than you think: "Everything …".
fn goes_along(of: &SoundOf) -> String {
    let all = match of {
        SoundOf::App(name) => {
            let app = name.as_deref().unwrap_or("the app");
            format!("{app} plays is shared, from its other windows too.")
        }
        SoundOf::Computer => "this computer plays is shared, except YAPP.".to_owned(),
    };
    format!("{all} Use headphones, or others may hear it twice.")
}

/// Why the sound of your share is off after the app went `away`, if it ends then: you don't
/// hear what plays, nor see that it's shared. The picture goes on, and a closed window
/// leaves what you share in front of you.
fn put_away_note(away: PutAway) -> Option<&'static str> {
    match away {
        PutAway::WindowClosed | PutAway::ByTheClock => None,
        PutAway::ScreenLocked => Some("The sound turned off when the screen locked."),
        PutAway::Asleep => {
            Some("The sound turned off when the computer or its screen went to sleep.")
        }
        PutAway::SwitchedUser => {
            Some("The sound turned off when you switched users or disconnected.")
        }
    }
}

impl Shell {
    /// The app went `away` from your sight: the sound of your share is off until you turn it
    /// on again, and you read why when you're back.
    pub(crate) fn share_sound_put_away(&mut self, away: PutAway, cx: &mut Context<Self>) {
        let Some((why, sound)) = put_away_note(away).zip(self.client.your_share_sound()) else {
            return;
        };
        // Also if it says it's off: it may have been turned on just now.
        self.client.send_share_sound(false);
        if sound_switch(&sound, None).on {
            self.your_share.sound_ended = Some(why);
        }
        cx.notify();
    }

    /// The switch was pressed: `on` from now on, or off.
    fn turn_share_sound(&mut self, on: bool, cx: &mut Context<Self>) {
        self.your_share.sound_ended = None;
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
        sound_switch(&OwnShareSound { of, state }, None)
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
