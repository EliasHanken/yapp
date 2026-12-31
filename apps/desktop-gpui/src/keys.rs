//! YAPP's keys, in one table ([`table`]): what each is called, where it works and what it
//! does. What binds them, tooltips and ⌘K read it, and so will the Shortcuts page and the
//! key sheet (docs/plans/2026-12-23-keyboard-and-accessibility.md), so a key that's shown is
//! always one that works. A test finds keys written anywhere else.

pub(crate) mod held;
mod layout;
mod table;
#[cfg(test)]
pub(crate) mod tests;

use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};

pub use held::{hold_back, is_pressed_anew, taken, tells, window_left};
pub use table::*;

use crate::ui::shortcut;

/// A group on the Shortcuts page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Anywhere,
    Channels,
    Message,
    Writing,
    Call,
    Reading,
    Lists,
    /// What people know from every other app, as arrows in a list: the page needn't list
    /// each.
    Usual,
}

/// Where you are when you ask for the keys there: each has a short sheet of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sheet {
    Channels,
    Messages,
    Writing,
    Call,
}

/// Makes the action.
type Does = fn() -> Box<dyn Action>;

#[derive(Clone, Copy)]
enum Acts {
    /// Any of the keys does it.
    Any(Does),
    /// Each key does its own, by its place among them: the workspaces' digits.
    Each(fn(usize) -> Box<dyn Action>),
}

/// One entry: keys that do one thing.
#[derive(Clone, Copy)]
pub struct Key {
    /// As GPUI writes them, `mod` for ⌘ or Ctrl: the one to show first, then others that do
    /// the same.
    pub keys: &'static [&'static str],
    /// What it does, in a few words.
    pub does: &'static str,
    /// The sheet it's on, and its turn there.
    // Read once there is a sheet.
    #[allow(dead_code)]
    pub sheet: Option<(Sheet, u8)>,
    /// Held down, it goes on: for moving and writing. What acts is done once a press
    /// ([`held`]).
    goes_on: bool,
    /// The key context it works in; none is everywhere.
    context: Option<&'static str>,
    /// None where the place itself hears it ([`Key::heard`]).
    action: Option<Acts>,
}

impl Key {
    const fn new(
        keys: &'static [&'static str],
        does: &'static str,
        context: &'static str,
        action: Does,
    ) -> Key {
        Key {
            context: Some(context),
            ..Key::anywhere(keys, does, action)
        }
    }

    /// Also in windows of ours that aren't the app's main one.
    const fn anywhere(keys: &'static [&'static str], does: &'static str, action: Does) -> Key {
        Key {
            action: Some(Acts::Any(action)),
            ..Key::heard(keys, does)
        }
    }

    /// Keys that are one thing to people, with an action each.
    const fn each(
        keys: &'static [&'static str],
        does: &'static str,
        context: &'static str,
        action: fn(usize) -> Box<dyn Action>,
    ) -> Key {
        Key {
            action: Some(Acts::Each(action)),
            context: Some(context),
            ..Key::heard(keys, does)
        }
    }

    /// Not bound: the place listens for it, with [`Key::is`].
    const fn heard(keys: &'static [&'static str], does: &'static str) -> Key {
        Key {
            keys,
            does,
            sheet: None,
            goes_on: false,
            context: None,
            action: None,
        }
    }

    const fn goes_on(self) -> Key {
        Key {
            goes_on: true,
            ..self
        }
    }

    const fn on_sheet(self, sheet: Sheet, turn: u8) -> Key {
        Key {
            sheet: Some((sheet, turn)),
            ..self
        }
    }

    /// The one to show, for tooltips and menus.
    pub const fn shown(&self) -> &'static str {
        self.keys[0]
    }

    /// The `nth` of its keys, to show beside what that one does.
    pub(crate) const fn nth(&self, nth: usize) -> &'static str {
        self.keys[nth]
    }

    /// [`Key::shown`] as this keyboard has it, to press as well as to show: for one some
    /// keyboards have elsewhere.
    pub fn here(&self, cx: &App) -> String {
        let shown = self.shown();
        layout::moved(shown, &layout::here(cx)).unwrap_or_else(|| {
            let command = match cfg!(target_os = "macos") {
                true => "cmd-",
                false => "ctrl-",
            };
            shown.replace("mod-", command)
        })
    }

    /// Whether `key`, as GPUI names it, is this one.
    pub fn is(&self, key: &str) -> bool {
        self.keys.contains(&key)
    }

    /// Its keys, each with what it does. None where the place itself hears them.
    fn actions(&self) -> impl Iterator<Item = (&'static str, Box<dyn Action>)> {
        let acts = self.action;
        self.keys.iter().enumerate().filter_map(move |(i, keys)| {
            let action = match acts? {
                Acts::Any(action) => action(),
                Acts::Each(action) => action(i),
            };
            Some((*keys, action))
        })
    }

    /// `keys` doing `action` where this one works.
    fn binding(&self, keys: &str, action: Box<dyn Action>, cx: &App) -> Option<KeyBinding> {
        let context = self
            .context
            .map(|context| table::works_in(context, keys))
            .map(|context| Rc::new(KeyBindingContextPredicate::parse(context).expect("a context")));
        KeyBinding::load(keys, action, context, false, None, cx)
            // The keyboard named it, so it may be one GPUI can't read.
            .inspect_err(|e| log::warn!("{keys} doesn't work: {e}"))
            .ok()
    }

    /// `keys` do it too, as on a keyboard that has it there.
    #[cfg(test)]
    pub fn bind(&self, keys: &str, cx: &mut App) {
        let (_, action) = self.actions().next().expect("bound");
        let binding = self.binding(keys, action, cx).expect("keys");
        cx.bind_keys([binding]);
    }
}

/// Every key, in the order the page shows them.
pub fn all() -> impl Iterator<Item = &'static Key> {
    TABLE.iter().flat_map(|(_, keys)| *keys)
}

/// Bind all of them, also where another keyboard has them once one is chosen.
pub fn bind_keys(cx: &mut App) {
    held::listen(cx);
    bind_for(&layout::here(cx), cx);
    cx.on_keyboard_layout_change(|cx| rebind(&layout::here(cx), cx))
        .detach();
}

/// As [`bind_for`], for another keyboard than before: what moved on that one goes.
fn rebind(moves: &layout::Moves, cx: &mut App) {
    // All of the app's keys are in the table, so none but ours are lost.
    cx.clear_key_bindings();
    bind_for(moves, cx);
}

/// Bind every key as it's written, and where the keyboard in use has it (`moves`).
fn bind_for(moves: &layout::Moves, cx: &mut App) {
    let mut bound = Vec::new();
    for key in all() {
        for (keys, action) in key.actions() {
            for keys in written(keys).into_iter().chain(layout::moved(keys, moves)) {
                bound.extend(key.binding(&keys, action.boxed_clone(), cx));
            }
        }
    }
    cx.bind_keys(bound);
}

/// `keys` with ⌘ and with Ctrl for `mod`: both work on every system.
fn written(keys: &str) -> Vec<String> {
    match keys.contains("mod-") {
        true => ["cmd-", "ctrl-"].map(|m| keys.replace("mod-", m)).into(),
        false => vec![keys.to_owned()],
    }
}

/// What a screen reader says `keys` do: "Command S: Keep the GIF as a favorite, or not."
pub fn spoken(keys: &[Key]) -> String {
    let each = keys
        .iter()
        .map(|k| format!("{}: {}.", shortcut::spoken(k.shown()), k.does));
    each.collect::<Vec<_>>().join(" ")
}
