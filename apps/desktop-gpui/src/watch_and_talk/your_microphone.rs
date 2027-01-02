//! Your own microphone, on a picture that has the window to itself: one small sign in its
//! corner, since the call's buttons aren't there to show you left it on.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, div,
};
use yapp_client_core::call::CallState;
use yapp_client_core::{ClientHandle, VoiceInput};

use crate::icons::{Icon, icon};
use crate::keys;
use crate::push_to_talk::key_label;
use crate::theme::Theme;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::voice::{Tone, call_line, microphone_line, no_microphone, tone_color};
use crate::voice_host;

/// The sign: how it looks, what it says, and the keys that change it.
struct Sign {
    icon: Icon,
    tone: Tone,
    says: String,
    keys: Option<&'static str>,
}

impl Sign {
    /// Nobody hears you, and no key of yours changes that.
    fn unheard(tone: Tone, says: impl Into<String>) -> Self {
        Sign {
            icon: Icon::Muted,
            tone,
            says: says.into(),
            keys: None,
        }
    }

    /// Off by your own choice, or on.
    fn yours(icon: Icon, tone: Tone, says: impl Into<String>, keys: &'static str) -> Self {
        Sign {
            icon,
            tone,
            says: says.into(),
            keys: Some(keys),
        }
    }
}

/// What to say of your microphone in the call this device is in. First what keeps you
/// unheard whatever you chose, as in the voice bar.
fn sign(client: &ClientHandle) -> Option<Sign> {
    client.voice_here()?;
    if let Some(held) = client.microphone_held_back() {
        let why = voice_host::held_back(held).map_or("You can't speak here yet", |(why, _)| why);
        return Some(Sign::unheard(Tone::Warn, why));
    }
    let call = client.call_state();
    if !matches!(call, CallState::Idle | CallState::Connected) {
        let why = no_microphone(call, client.microphone_state())
            .unwrap_or("Nobody hears you yet: the call is connecting");
        let tone = call_line(true, call, "").tone;
        return Some(Sign::unheard(tone, why.trim_end_matches('.')));
    }
    if let Some(line) = microphone_line(true, call, client.microphone_state()) {
        return Some(Sign::unheard(line.tone, line.heading));
    }
    let choice = client.voice_choice();
    Some(if choice.self_deaf {
        let says = "You're deafened, and nobody hears you";
        Sign::yours(Icon::Deafen, Tone::Bad, says, keys::DEAFEN.shown())
    } else if choice.self_mute {
        let says = "Your microphone is muted";
        Sign::yours(Icon::Muted, Tone::Bad, says, keys::MUTE.shown())
    } else if client.mic_open() {
        let says = "Your microphone is on";
        Sign::yours(Icon::Mic, Tone::Good, says, keys::MUTE.shown())
    } else if client.voice_input() == VoiceInput::PushToTalk {
        Sign::unheard(
            Tone::Quiet,
            match client.push_to_talk_key() {
                Some(key) => format!("Your microphone is off. Hold {} to talk", key_label(&key)),
                None => "Your microphone is off. Set a push-to-talk key in Settings".to_owned(),
            },
        )
    } else {
        Sign::unheard(Tone::Quiet, "Your microphone is off for now")
    })
}

/// The sign for `client`'s call, if it's in one. It only tells: a press on a picture that
/// opened your microphone would be worse than none.
pub(super) fn render(client: &ClientHandle, t: &Theme) -> Option<AnyElement> {
    let Sign {
        icon: glyph,
        tone,
        says,
        keys,
    } = sign(client)?;
    let says = SharedString::from(says);
    Some(
        div()
            .id("your-microphone")
            .debug_selector(|| "your-microphone".to_owned())
            .role(Role::Status)
            .aria_label(says.clone())
            .tip(Tooltip::with_keys(says, keys, *t))
            .flex_none()
            .p(Theme::space(1))
            .child(icon(glyph, 16.0, tone_color(tone, &t.colors)))
            .into_any_element(),
    )
}
