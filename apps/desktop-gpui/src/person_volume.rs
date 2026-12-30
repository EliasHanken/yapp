//! How loud someone in voice is for you, in the app: a slider and Mute for me in their
//! menu, and a small sign beside them wherever they show in voice once that isn't the
//! usual. The choice is client-core's (`yapp_client_core::call::PersonVolume`), for you
//! alone and on this device.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div,
};
use yapp_client_core::call::PersonVolume;
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use crate::icons::{Icon, icon};
use crate::person_menu::PersonAction;
use crate::shell::Shell;
use crate::ui::menu::{MenuItem, MenuSlider, Scale};
use crate::ui::tooltip::Tooltip;
use crate::voice::describe;

const SCALE: Scale = Scale {
    least: 0,
    most: PersonVolume::MOST,
    step: 5,
    usual: PersonVolume::USUAL,
};

/// The menu's rows for someone who is as loud as `volume` for you.
pub(crate) fn volume_actions(volume: PersonVolume) -> [PersonAction; 2] {
    [
        PersonAction::Volume(volume),
        PersonAction::MuteForMe(!volume.is_muted()),
    ]
}

/// The slider, at `volume`. Moving it unmutes them: you want to hear the difference.
/// Enter unmutes them too, as loud as they were.
pub(crate) fn slider(volume: PersonVolume) -> MenuSlider<PersonAction> {
    let slider = MenuSlider::new(
        "Volume",
        glyph(volume),
        SCALE,
        volume.percent(),
        |percent| PersonAction::Volume(PersonVolume::new(percent)),
    );
    match volume.is_muted() {
        true => slider
            .said("Muted")
            .on_enter(PersonAction::Volume(volume.muted(false))),
        false => slider,
    }
}

/// Mute for me, or the way back.
pub(crate) fn mute_item(mute: bool) -> MenuItem<PersonAction> {
    let (glyph, label) = match mute {
        true => (Icon::Silent, "Mute for me"),
        false => (Icon::Voice, "Unmute for me"),
    };
    MenuItem::new(PersonAction::MuteForMe(mute), label).icon(glyph)
}

fn glyph(volume: PersonVolume) -> Icon {
    match volume.percent() {
        _ if volume.is_silent() => Icon::Silent,
        ..PersonVolume::USUAL => Icon::Quieter,
        _ => Icon::Voice,
    }
}

/// What isn't usual about how you hear someone, in words; `None` when nothing is. A
/// `blocked` person is muted without your having muted them, so it says why.
fn in_words(volume: PersonVolume, blocked: bool) -> Option<String> {
    match volume.percent() {
        _ if volume.is_muted() && blocked => Some("blocked: muted for you".into()),
        _ if volume.is_muted() => Some("muted for you".into()),
        PersonVolume::USUAL => None,
        percent => Some(format!("at {percent} % for you")),
    }
}

impl Shell {
    /// How someone in voice is read out: [`describe`], how loud they are for you if
    /// that isn't the usual, whether they're speaking, and the sound they just played.
    pub(crate) fn describe_in_voice(
        &self,
        name: &str,
        state: &VoiceStateDto,
        speaking: bool,
    ) -> String {
        let volume = self.volume_in_words(state.user_id);
        let played = (self.just_played(state.user_id)).map(|name| format!("played {name}"));
        let sound = self.sound_in_words(state.user_id);
        let mut said = describe(name, state);
        let aside = self.aside_mark(state).map(crate::aside::words::within);
        let unheard = self.is_unheard(state.user_id);
        for more in volume
            .as_deref()
            .into_iter()
            .chain(aside.as_deref())
            .chain(unheard.then_some("you can't hear them"))
            .chain(sound.as_deref())
            .chain(speaking.then_some("speaking"))
            .chain(played.as_deref())
        {
            said.push_str(", ");
            said.push_str(more);
        }
        said
    }

    /// What isn't usual about how you hear `user`, in words, if anything.
    pub(crate) fn volume_in_words(&self, user: UserId) -> Option<String> {
        in_words(
            self.client.person_volume(user),
            self.client.is_blocked(user),
        )
    }

    /// The sign beside `user`, `size` across, while they aren't as loud as usual for
    /// you; its words show when the pointer rests on it. `place` tells it from the same
    /// person's sign elsewhere.
    pub(crate) fn volume_sign(&self, place: &str, user: UserId, size: f32) -> Option<AnyElement> {
        let words = self.volume_in_words(user)?;
        let mut letters = words.chars();
        let capital = letters.next()?.to_uppercase();
        let words = format!("{capital}{}", letters.as_str());
        let id = format!("{place}-volume-{user}");
        let sign = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .flex_none()
            .child(icon(
                glyph(self.client.person_volume(user)),
                size,
                self.theme.colors.muted,
            ))
            .tooltip(Tooltip::builder(words, self.theme));
        Some(sign.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_isnt_usual_has_words_and_a_mute_says_so_first() {
        let words = |volume| in_words(volume, false).unwrap_or_default();
        assert_eq!(words(PersonVolume::default()), "");
        assert_eq!(words(PersonVolume::new(80)), "at 80 % for you");
        assert_eq!(words(PersonVolume::new(0)), "at 0 % for you");
        let muted = PersonVolume::new(80).muted(true);
        assert_eq!(words(muted), "muted for you");
        let blocked = |volume| in_words(volume, true).unwrap_or_default();
        assert_eq!(blocked(muted), "blocked: muted for you");
        assert_eq!(
            blocked(PersonVolume::new(80)),
            "at 80 % for you",
            "your choice"
        );
    }

    #[test]
    fn the_sign_tells_silent_quieter_and_louder_apart_without_colour() {
        assert_eq!(glyph(PersonVolume::new(80)), Icon::Quieter);
        assert_eq!(glyph(PersonVolume::new(150)), Icon::Voice);
        assert_eq!(glyph(PersonVolume::new(0)), Icon::Silent);
        assert_eq!(glyph(PersonVolume::default().muted(true)), Icon::Silent);
    }
}
