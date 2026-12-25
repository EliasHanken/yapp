//! The key you hold to talk aside, in the app's window: yours to set, kept on this device,
//! without modifiers, as push-to-talk's (`push_to_talk.rs`). While someone is chosen it
//! doesn't type. One that works while another app is in front needs the system's leave, and
//! comes with push-to-talk's.
//!
//! Only letting go ends talking aside, so it's let go of here whenever a release could go
//! unseen: the window loses the keyboard, the screen locks, the window closes.

use gpui::{Context, KeyDownEvent, KeyUpEvent, Keystroke};
use yapp_client_core::ClientHandle;

use crate::shell::{ModalKind, Shell};

/// Whether `keystroke` is the key for talking aside, pressed on its own (with Shift at
/// most): a shortcut that contains it stays a shortcut.
fn is_aside_key(client: &ClientHandle, keystroke: &Keystroke) -> bool {
    let m = keystroke.modifiers;
    !(m.control || m.alt || m.platform || m.function)
        && client.aside_key().as_deref() == Some(keystroke.key.as_str())
}

impl Shell {
    /// A key went down, before anything in the window gets it: the one you're setting, the
    /// one for talking aside, or push-to-talk's.
    pub(crate) fn held_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.aside_key_down(ev, cx) {
            self.talk_key_down(ev, cx);
        }
    }

    pub(crate) fn held_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        self.aside_key_up(ev, cx);
        self.talk_key_up(ev, cx);
    }

    /// Whether the key was this one's.
    fn aside_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.aside.setting_key {
            cx.stop_propagation();
            self.set_aside_key(Some(ev.keystroke.key.clone()), cx);
            return true;
        }
        // Settings may be waiting for a key of its own.
        if self.modal_is(ModalKind::Settings) || !is_aside_key(&self.client, &ev.keystroke) {
            return false;
        }
        // With nobody chosen it's a key like any other.
        if self.client.talking_aside().is_none() {
            return false;
        }
        cx.stop_propagation();
        self.hold_aside(true, cx);
        true
    }

    /// Lets go whatever changed while the key was down (whom you chose, the key itself).
    fn aside_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        if self.client.aside_key().as_deref() == Some(ev.keystroke.key.as_str()) {
            self.hold_aside(false, cx);
        }
    }

    /// You hold it from now on, by the key or the chip, or let go. Deafened you can't begin:
    /// you wouldn't hear what they answer.
    pub(super) fn hold_aside(&mut self, held: bool, cx: &mut Context<Self>) {
        if held && self.client.voice_choice().self_deaf {
            return;
        }
        if !held {
            self.aside.locked = false;
        }
        self.client.hold_aside(held);
        cx.notify();
    }

    /// The release of the key may go unseen from here on: it counts as let go. So does what
    /// was held by Enter.
    pub(crate) fn let_go_of_aside_key(&mut self) {
        self.aside.locked = false;
        self.aside.pressing = false;
        self.client.hold_aside(false);
    }

    /// Wait for the key to hold from now on: the next one pressed.
    pub(super) fn ask_for_aside_key(&mut self, cx: &mut Context<Self>) {
        self.aside.setting_key = true;
        cx.notify();
    }

    /// Escape while the key is waited for: no key after all. Whether one was.
    pub(crate) fn stop_setting_aside_key(&mut self, cx: &mut Context<Self>) -> bool {
        let was = std::mem::take(&mut self.aside.setting_key);
        if was {
            cx.notify();
        }
        was
    }

    /// The key is `key` from now on, or none.
    pub(super) fn set_aside_key(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.aside.setting_key = false;
        let client = self.client.clone();
        let saved = async move { client.set_aside_key(key.as_deref()).await };
        self.voice_job(saved, cx);
        cx.notify();
    }
}
