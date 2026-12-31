//! Push-to-talk in the app window (M2a slice 4): while the mode is on and the seat is on
//! this device, holding the chosen key opens the microphone, and the key doesn't type.
//! A global key (working while another app is in front) needs OS permissions and comes
//! later. The key is stored as GPUI's key name, without modifiers.
//!
//! Once its release may go unheard, it counts as let go: as ⌘ goes down
//! ([`Shell::modifiers_changed`]), and as the window is left, put away or closed.

use gpui::{Context, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers};
use yapp_client_core::{ClientHandle, VoiceInput};

use crate::aside::keeps_its_name;
use crate::shell::Shell;

/// A key's name for people: letters upper case, named keys capitalized.
pub(crate) fn key_label(key: &str) -> String {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(only), None) => only.to_uppercase().collect(),
        _ => {
            let mut label = String::new();
            let mut chars = key.chars();
            if let Some(first) = chars.next() {
                label.extend(first.to_uppercase());
                label.push_str(chars.as_str());
            }
            label
        }
    }
}

/// Whether `keystroke` is the push-to-talk key, pressed on its own (with Shift at
/// most): a shortcut that contains it, such as ⌘V for V, stays a shortcut.
fn is_talk_key(client: &ClientHandle, keystroke: &Keystroke) -> bool {
    let m = keystroke.modifiers;
    !(m.control || m.alt || m.platform || m.function)
        && client.push_to_talk_key().as_deref() == Some(keystroke.key.as_str())
}

/// Whether push-to-talk is in force for `client` now.
fn talking_applies(client: &ClientHandle) -> bool {
    client.voice_input() == VoiceInput::PushToTalk && client.voice_here().is_some()
}

impl Shell {
    pub(crate) fn talk_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        // Settings may be waiting for a new key, which must reach it.
        if (self.settings_popup()).is_some_and(|settings| settings.read(cx).waits_for_a_key()) {
            return;
        }
        if talking_applies(&self.client) && is_talk_key(&self.client, &ev.keystroke) {
            self.client.set_talking(true);
            self.modifiers_heard = ev.keystroke.modifiers;
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Lets go whatever changed while the key was down (the mode, the seat).
    pub(crate) fn talk_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        if self.client.push_to_talk_key().as_deref() == Some(ev.keystroke.key.as_str()) {
            self.client.set_talking(false);
            cx.notify();
        }
    }

    /// Whether a key that's held is let go of, now that `now` are down. macOS says nothing of
    /// a key that comes up while ⌘ is down, and with another modifier some come up under
    /// another name, "Å" for "å". A key that is still down after all is repeated, and holds
    /// again.
    pub(crate) fn modifiers_changed(&mut self, now: Modifiers, cx: &mut Context<Self>) {
        // GPUI on macOS leaves out a change to what it believes is down already, such as ⌘
        // after ⌘Tab. The next one then tells of nothing new.
        let before = std::mem::replace(&mut self.modifiers_heard, now);
        let unheard = now.platform || cfg!(target_os = "macos") && before == now;
        let key = self.client.push_to_talk_key();
        if unheard || !key.is_some_and(|key| keeps_its_name(&key)) {
            self.let_go_of_talk_key();
        }
        if unheard {
            self.let_go_of_aside_key(cx);
            self.lose_ask_key(cx);
        }
    }

    /// Its key-up may never come: the window went to the background, say.
    pub(crate) fn let_go_of_talk_key(&mut self) {
        self.client.set_talking(false);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod names {
    use super::*;

    #[test]
    fn keys_are_named_for_people() {
        assert_eq!(key_label("f13"), "F13");
        assert_eq!(key_label("`"), "`");
        assert_eq!(key_label("v"), "V");
        assert_eq!(key_label("space"), "Space");
        assert_eq!(key_label(""), "");
    }
}
