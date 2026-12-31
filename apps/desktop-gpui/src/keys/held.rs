//! A key held down: the system presses it again and again, and GPUI's bindings don't say
//! which press is which. Moving goes on while you hold; what acts happens once, or a held
//! Enter would put a GIF in the message and then send it. And a press belongs to what it
//! began: once it has acted, its repeats do nothing, wherever the keys went meanwhile.
//!
//! Whether a press is a repeat is only told to those who listen for the key itself. So when
//! the same key comes twice without having come up, this holds the binding back, and
//! [`tells`], first in the window, has the answer: a repeat ends there, and a new press
//! goes on as if nothing had been (macOS doesn't say that a key came up while ⌘ is down).
//!
//! On X11 GPUI has no answer: it says of every press that it isn't a repeat. But it leaves
//! out the key-ups between repeats, and only those: a second press comes with the first
//! one's key-up, being more than 20 ms after it. So on Linux the same key again without a
//! key-up is a repeat. A window that isn't in front hears no key-up, so after that it's
//! asked again. This is by reading GPUI's X11 client and with made-up events; it wasn't
//! tried on a real X11 desktop.

use std::collections::HashSet;

use gpui::{App, Global, InteractiveElement, KeyBinding, Keystroke, Window};

use super::all;

/// A key that's down, as far as we know.
struct Down {
    key: String,
    /// It did something that isn't to be repeated.
    acted: bool,
    /// It may have come up while another window was in front.
    missed: bool,
}

struct Pressed {
    /// The actions that go on. Any other is done once a press, so a new one is safe.
    going_on: HashSet<&'static str>,
    /// Every key-up is told, but for those between repeats.
    tells_key_ups: bool,
    /// The one pressed last at the end: only that one repeats.
    down: Vec<Down>,
    /// Held back until we know whether it's a repeat.
    asking: Option<Keystroke>,
    /// The next press is one that was held back and is new.
    is_new: bool,
    /// The one that's going on is.
    is_anew: bool,
}

impl Global for Pressed {}

pub(super) fn listen(cx: &mut App) {
    if cx.has_global::<Pressed>() {
        return;
    }
    let going_on = all().filter(|key| key.goes_on);
    cx.set_global(Pressed {
        going_on: going_on
            .flat_map(|key| key.actions().map(|(_, action)| action.name()))
            .collect(),
        // Presses made by tests have no key-up: every second one would be a repeat. Those
        // about X11 say so themselves (`as_on_x11`).
        tells_key_ups: cfg!(all(target_os = "linux", not(test))),
        down: Vec::new(),
        asking: None,
        is_new: false,
        is_anew: false,
    });
    cx.intercept_keystrokes(|event, window, cx| {
        let now = &event.keystroke;
        let (bound, _) = (cx.key_bindings().borrow())
            .bindings_for_input(std::slice::from_ref(now), &event.context_stack);
        let pressed = cx.global_mut::<Pressed>();
        let once = |b: &KeyBinding| !pressed.going_on.contains(b.action().name());
        let acts = bound.first().is_some_and(once);
        let is_new = std::mem::take(&mut pressed.is_new);
        pressed.is_anew = is_new;
        let again = pressed.down.last().filter(|d| !is_new && d.key == now.key);
        let Some(again) = again else {
            pressed.down.retain(|d| d.key != now.key);
            pressed.down.push(Down {
                key: now.key.clone(),
                acted: acts,
                missed: false,
            });
            return;
        };
        if !acts && !again.acted {
            return;
        }
        if pressed.tells_key_ups && !again.missed {
            return cx.stop_propagation();
        }
        hold_back(now.clone(), window, cx);
    })
    .detach();
}

/// The press that's going on does nothing until it's known whether it's a repeat. A new one is
/// then made once more, and [`is_pressed_anew`]. For who intercepts it, in a window that [`tells`].
pub fn hold_back(press: Keystroke, window: &Window, cx: &mut App) {
    cx.stop_propagation();
    if !cx.has_global::<Pressed>() {
        return;
    }
    // Held back already, it comes once.
    if cx.global_mut::<Pressed>().asking.replace(press).is_some() {
        return;
    }
    window.defer(cx, |window, cx| {
        let pressed = cx.global_mut::<Pressed>();
        if let Some(new) = pressed.asking.take() {
            pressed.is_new = true;
            window.dispatch_keystroke(new, cx);
        }
    });
}

/// Whether the press that's going on was held back, and is no repeat.
pub fn is_pressed_anew(cx: &App) -> bool {
    cx.try_global::<Pressed>().is_some_and(|p| p.is_anew)
}

/// Another window is in front now: keys may come up without this one hearing it. For
/// whoever draws with [`tells`].
pub fn window_left(cx: &mut App) {
    if cx.has_global::<Pressed>() {
        for key in &mut cx.global_mut::<Pressed>().down {
            key.missed = true;
        }
    }
}

/// The press that's going on was taken before any binding: if it was held back, it isn't
/// made anew.
pub fn taken(cx: &mut App) {
    if cx.has_global::<Pressed>() {
        cx.global_mut::<Pressed>().asking = None;
    }
}

/// `el`, the outermost of a window, tells repeats from new presses. Before any other
/// listener of its keys: one that's held back gets no further than the first.
pub fn tells<E: InteractiveElement>(el: E) -> E {
    el.capture_key_down(|event, _, cx| {
        if event.is_held
            && cx.has_global::<Pressed>()
            && cx.global_mut::<Pressed>().asking.take().is_some()
        {
            cx.stop_propagation();
        }
    })
    .capture_key_up(|event, _, cx| {
        if cx.has_global::<Pressed>() {
            cx.global_mut::<Pressed>().comes_up(&event.keystroke.key);
        }
    })
}

impl Pressed {
    fn comes_up(&mut self, key: &str) {
        let before = self.down.len();
        self.down.retain(|d| d.key != key);
        if self.down.len() == before {
            // It went down by another name: `:` comes up as `.` once ⇧ is up. Which one it
            // was isn't told, and a press that's taken for a repeat would be lost.
            self.down.clear();
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// As on X11, where a repeat isn't said to be one and has no key-up before it.
    pub(crate) fn as_on_x11(cx: &mut App) {
        cx.global_mut::<Pressed>().tells_key_ups = true;
    }
}
