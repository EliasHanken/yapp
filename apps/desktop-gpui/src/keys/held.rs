//! A key held down: the system presses it again and again, and GPUI's bindings don't say
//! which press is which. Moving goes on while you hold; what acts happens once, or a held
//! Enter would put a GIF in the message and then send it. And a press belongs to what it
//! began: once it has acted, its repeats do nothing, wherever the keys went meanwhile.
//!
//! Whether a press is a repeat is only told to those who listen for the key itself. So when
//! the same key comes twice without having come up, this holds the binding back, and
//! [`tells`], first in the window, has the answer: a repeat ends there, and a new press
//! goes on as if nothing had been (macOS doesn't say that a key came up while ⌘ is down).

use std::collections::HashSet;

use gpui::{App, Global, InteractiveElement, KeyBinding, Keystroke};

use super::all;

#[derive(Default)]
struct Pressed {
    /// The actions that go on. Any other is done once a press, so a new one is safe.
    going_on: HashSet<&'static str>,
    /// The key pressed last, while it's down as far as we know.
    key: Option<String>,
    /// It did something that isn't to be repeated.
    acted: bool,
    /// Held back until we know whether it's a repeat.
    asking: Option<Keystroke>,
    /// The next press is one that was held back and is new.
    is_new: bool,
}

impl Global for Pressed {}

pub(super) fn listen(cx: &mut App) {
    if cx.has_global::<Pressed>() {
        return;
    }
    let going_on = all().filter(|key| key.goes_on);
    cx.set_global(Pressed {
        going_on: going_on
            .filter_map(|key| Some(key.action?().name()))
            .collect(),
        ..Default::default()
    });
    cx.intercept_keystrokes(|event, window, cx| {
        let now = &event.keystroke;
        let (bound, _) = (cx.key_bindings().borrow())
            .bindings_for_input(std::slice::from_ref(now), &event.context_stack);
        let pressed = cx.global_mut::<Pressed>();
        let once = |b: &KeyBinding| !pressed.going_on.contains(b.action().name());
        let acts = bound.first().is_some_and(once);
        let is_new = std::mem::take(&mut pressed.is_new);
        if is_new || pressed.key.as_ref() != Some(&now.key) {
            pressed.key = Some(now.key.clone());
            pressed.acted = acts;
            return;
        }
        if !acts && !pressed.acted {
            return;
        }
        pressed.asking = Some(now.clone());
        cx.stop_propagation();
        window.defer(cx, |window, cx| {
            let pressed = cx.global_mut::<Pressed>();
            if let Some(new) = pressed.asking.take() {
                pressed.is_new = true;
                window.dispatch_keystroke(new, cx);
            }
        });
    })
    .detach();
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
            let pressed = cx.global_mut::<Pressed>();
            pressed.key.take_if(|key| *key == event.keystroke.key);
        }
    })
}
