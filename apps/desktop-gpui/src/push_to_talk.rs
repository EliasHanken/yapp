//! Push-to-talk in the app window (M2a slice 4): while the mode is on and the seat is on
//! this device, holding the chosen key opens the microphone, and the key doesn't type.
//! A global key (working while another app is in front) needs OS permissions and comes
//! later. The key is stored as GPUI's key name, without modifiers.

use gpui::{Context, KeyDownEvent, KeyUpEvent, Keystroke};
use yapp_client_core::{ClientHandle, VoiceInput};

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

/// Whether `keystroke` is the push-to-talk key, in force for `client` now.
fn is_talk_key(client: &ClientHandle, keystroke: &Keystroke) -> bool {
    client.voice_input() == VoiceInput::PushToTalk
        && client.voice_here().is_some()
        && client.push_to_talk_key().as_deref() == Some(keystroke.key.as_str())
}

impl Shell {
    pub(crate) fn talk_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if is_talk_key(&self.client, &ev.keystroke) {
            self.client.set_talking(true);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(crate) fn talk_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        if is_talk_key(&self.client, &ev.keystroke) {
            self.client.set_talking(false);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The window went to the background: its key-up may never come.
    pub(crate) fn let_go_of_talk_key(&mut self) {
        self.client.set_talking(false);
    }
}

#[cfg(test)]
mod tests {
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
