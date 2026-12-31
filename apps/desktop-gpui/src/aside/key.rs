//! What holds talking aside: the key, in the app's window, the mouse on the chip, or Enter on
//! it. Each lets go only of what it holds itself, and the client is told one thing: whether
//! any of them still does ([`Shell::follow_holds`]).
//!
//! **The key** is yours to set, kept on this device, without modifiers, as push-to-talk's
//! (`push_to_talk.rs`). While someone is chosen it does nothing else in the window: it's taken
//! before the app's own keys, or one of those could have it while you believe that only a few
//! hear you. One that works while another app is in front needs the system's leave, and comes
//! with push-to-talk's.
//!
//! All of it is let go of whenever a release could go unseen: the window loses the keyboard,
//! the screen locks, the window closes, or the chat makes way for another screen. The key also
//! as ⌘ goes down ([`Shell::modifiers_changed`]).

use gpui::{Context, KeyUpEvent, Keystroke, KeystrokeEvent, Subscription, Window};
use yapp_client_core::VoiceInput;

use crate::push_to_talk::key_label;
use crate::shell::Shell;

/// What's holding it now.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Holds {
    /// The key that went down, by its name: another may be set before it comes up.
    key: Option<String>,
    /// The mouse went down on the chip and hasn't come up.
    mouse: bool,
    /// Enter on the chip, until it's pressed there again.
    locked: bool,
}

impl Holds {
    fn any(&self) -> bool {
        self.key.is_some() || self.mouse || self.locked
    }

    pub(super) fn is_locked(&self) -> bool {
        self.locked
    }
}

/// Without these the app can't be used by keyboard alone.
const NEEDED: &[&str] = &[
    "enter",
    "tab",
    "backspace",
    "delete",
    "up",
    "down",
    "left",
    "right",
];

/// GPUI's names for a modifier that was pressed and let go of.
const MODIFIERS: &[&str] = &["shift", "control", "alt", "platform", "function"];

/// Whether `key` is called the same with Shift on every system: A to Z, Space and F1 to F35.
/// Another is called by what it writes, "å" and then "Å", or on Linux by a name that Shift
/// changes too, so that its release could be taken for another key's.
pub(crate) fn keeps_its_name(key: &str) -> bool {
    match key.strip_prefix('f') {
        Some(number) if !number.is_empty() => (1..=35).any(|n: u8| n.to_string() == number),
        _ => key == "space" || matches!(key.as_bytes(), [b'a'..=b'z']),
    }
}

/// Whether `keystroke` is `key`, pressed on its own (with Shift at most): a shortcut that
/// contains it stays a shortcut.
pub(crate) fn is_alone(keystroke: &Keystroke, key: Option<&str>) -> bool {
    let m = keystroke.modifiers;
    !(m.control || m.alt || m.platform || m.function) && key == Some(keystroke.key.as_str())
}

/// Why a key can't be one to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// Part of a shortcut, or nothing yet.
    Modifier,
    Because(&'static str),
}

/// Whether `keystroke` is no key to hold, and why.
pub(crate) fn unfit_to_hold(keystroke: &Keystroke) -> Option<Unfit> {
    let key = keystroke.key.as_str();
    if MODIFIERS.contains(&key) {
        Some(Unfit::Modifier)
    } else if NEEDED.contains(&key) || !is_alone(keystroke, Some(key)) {
        let why = "The app needs that key. Press another, by itself.";
        Some(Unfit::Because(why))
    } else if !keeps_its_name(key) {
        let why = "With Shift down, letting go of that key could be missed. Press an F-key, Space \
                   or a letter from A to Z.";
        Some(Unfit::Because(why))
    } else {
        None
    }
}

/// Hands `shell` each key pressed in its window before the app's bindings see it.
pub(super) fn listen(window: &Window, cx: &mut Context<Shell>) -> Subscription {
    let (shell, its_window) = (cx.weak_entity(), window.window_handle());
    cx.intercept_keystrokes(move |event: &KeystrokeEvent, window, cx| {
        if window.window_handle() != its_window {
            return;
        }
        let took = shell.update(cx, |shell, cx| shell.aside_key_down(&event.keystroke, cx));
        if took.unwrap_or_default() {
            crate::keys::taken(cx);
            cx.stop_propagation();
        }
    })
}

impl Shell {
    /// The key to hold, if one is set whose release is always seen.
    pub(super) fn aside_key(&self) -> Option<String> {
        self.client.aside_key().filter(|key| keeps_its_name(key))
    }

    /// A key kept from before this was looked at, and which isn't sure: it goes, and that's
    /// said.
    pub(super) fn drop_a_key_that_isnt_sure(&mut self, cx: &mut Context<Self>) {
        let kept = self.client.aside_key();
        if let Some(key) = kept.filter(|key| !keeps_its_name(key)) {
            let went = format!(
                "{} no longer works for talking aside: with Shift down, letting go of it could \
                 be missed. Set an F-key, Space or a letter from A to Z.",
                key_label(&key)
            );
            self.set_aside_key(None, cx);
            self.show_toast(went, None, cx);
        }
    }

    /// Whether the key was for talking aside: the one that's being set, or the one to hold.
    fn aside_key_down(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        // ⌘ is down, whether or not that was said.
        if keystroke.modifiers.platform {
            self.modifiers_changed(keystroke.modifiers, cx);
        }
        if self.aside.setting_key {
            self.aside_key_chosen(keystroke, cx);
            return true;
        }
        // Settings may be waiting for one of its own. With nobody chosen, nor asked
        // for, it's a key like any other.
        let settings = self.settings_panel();
        if settings.is_some_and(|panel| panel.read(cx).waits_for_talk_key())
            || self.client.talking_aside().is_none() && self.aside_wanted().is_empty()
            || !is_alone(keystroke, self.aside_key().as_deref())
        {
            return false;
        }
        if self.may_hold() {
            self.aside.holds.key = Some(keystroke.key.clone());
            self.modifiers_heard = keystroke.modifiers;
            self.follow_holds(cx);
        }
        true
    }

    pub(crate) fn aside_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        if self.aside.holds.key.as_ref() == Some(&ev.keystroke.key) {
            self.let_go_of_aside_key(cx);
        }
    }

    /// The key holds it no longer. What the mouse or Enter holds stays.
    pub(crate) fn let_go_of_aside_key(&mut self, cx: &mut Context<Self>) {
        if self.aside.holds.key.take().is_some() {
            self.follow_holds(cx);
        }
    }

    /// Deafened you can't begin: you wouldn't hear what they answer.
    fn may_hold(&self) -> bool {
        !self.client.voice_choice().self_deaf
    }

    /// The mouse went down on the chip.
    pub(super) fn press_the_chip(&mut self, cx: &mut Context<Self>) {
        if self.may_hold() {
            self.aside.holds.mouse = true;
            self.follow_holds(cx);
        }
    }

    /// The mouse came up, wherever it is by now.
    pub(super) fn let_go_of_the_chip(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.aside.holds.mouse) {
            self.follow_holds(cx);
        }
    }

    /// The sidebar is away and the chip with it: the mouse can't be heard letting go of it,
    /// nor is it seen that a key is waited for. What Enter holds stays, and the rail says so.
    pub(crate) fn chip_out_of_sight(&mut self, cx: &mut Context<Self>) {
        self.aside.setting_key = false;
        self.aside.menu.dismiss();
        self.let_go_of_the_chip(cx);
    }

    /// Enter on the chip: held from now on, or no longer.
    pub(super) fn lock_aside(&mut self, cx: &mut Context<Self>) {
        let holds = &self.aside.holds;
        self.aside.holds.locked = !holds.locked && self.may_hold();
        self.follow_holds(cx);
    }

    /// Enter holds it no longer: you're done with those you chose.
    pub(super) fn unlock_aside(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.aside.holds.locked) {
            self.follow_holds(cx);
        }
    }

    /// The call is over and the chip with it, so nothing on it can be let go of any more. A
    /// key that's down stays held: its release is seen, and what's said until then isn't for
    /// the next call.
    pub(super) fn chip_gone(&mut self, cx: &mut Context<Self>) {
        self.aside.holds.mouse = false;
        self.aside.holds.locked = false;
        self.follow_holds(cx);
    }

    fn follow_holds(&mut self, cx: &mut Context<Self>) {
        self.client.hold_aside(self.aside.holds.any());
        cx.notify();
    }

    /// A release may go unseen from here on: it counts as let go. So does what was held by
    /// Enter.
    pub(crate) fn let_go_of_aside(&mut self) {
        self.aside.holds = Holds::default();
        self.aside.setting_key = false;
        self.client.hold_aside(false);
    }

    /// Wait for the key to hold from now on: the next one pressed.
    pub(super) fn ask_for_aside_key(&mut self, cx: &mut Context<Self>) {
        self.aside.setting_key = true;
        cx.notify();
    }

    /// `keystroke` came while a key was waited for. Escape leaves it as it was.
    fn aside_key_chosen(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let key = keystroke.key.as_str();
        let talks_to_all = self.client.voice_input() == VoiceInput::PushToTalk
            && self.client.push_to_talk_key().as_deref() == Some(key);
        if key == "escape" {
            self.aside.setting_key = false;
            cx.notify();
        } else if let Some(unfit) = unfit_to_hold(keystroke) {
            if let Unfit::Because(why) = unfit {
                self.show_toast(why, None, cx);
            }
        } else if talks_to_all {
            self.show_toast(
                "That's the key for talking to everyone. Press another.",
                None,
                cx,
            );
        } else {
            self.set_aside_key(Some(key.to_owned()), cx);
        }
    }

    /// The key is `key` from now on, or none.
    pub(crate) fn set_aside_key(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.aside.setting_key = false;
        let client = self.client.clone();
        let saved = async move { client.set_aside_key(key.as_deref()).await };
        self.voice_job(saved, cx);
        cx.notify();
    }
}
