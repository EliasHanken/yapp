//! YAPP's keys, in one table: what each is called, where it works and what it does. What
//! binds them, tooltips and what screen readers say all read it, and so will the Shortcuts
//! page and the key sheet (docs/plans/2026-12-23-keyboard-and-accessibility.md), so a key
//! that's shown is always one that works.
//!
//! It holds the keys made since that plan. The older ones are still bound where they're
//! used, and move here next.

mod held;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};

pub use held::tells;

use crate::emoji_picker::{ClosePicker, IntoGrid, PICKER_CONTEXT, PickKind};
use crate::gif_shelf::{SendGif, StarGif};
use crate::message_row::{LIST_CONTEXT, ReactAgain};
use crate::shell::{LastPlace, OpenGifs};
use crate::ui::{grid, shortcut};

/// Where a key belongs: a group on the Shortcuts page, and for some a place with a key
/// sheet of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Channels,
    Message,
    Writing,
    Lists,
}

/// One entry: keys that do one thing.
pub struct Key {
    /// As GPUI writes them, `mod` for ⌘ or Ctrl: the one to show first, then others that do
    /// the same.
    pub keys: &'static [&'static str],
    /// What it does, in a few words.
    pub does: &'static str,
    // The Shortcuts page and the key sheet read these two.
    #[allow(dead_code)]
    pub place: Place,
    /// Its turn on the key sheet of its place; none is only on the page. The page has them
    /// in the table's order.
    #[allow(dead_code)]
    pub on_sheet: Option<u8>,
    /// The key context it works in.
    context: &'static str,
    /// Held down, it goes on: for moving. What acts is done once a press ([`held`]).
    repeats: bool,
    action: fn() -> Box<dyn Action>,
}

impl Key {
    /// The one to show, for tooltips and menus.
    pub const fn shown(&self) -> &'static str {
        self.keys[0]
    }
}

pub const LAST_PLACE: Key = Key {
    keys: &["ctrl-tab"],
    does: "The last place you were, and back",
    place: Place::Channels,
    on_sheet: Some(3),
    context: "Shell",
    repeats: false,
    action: || Box::new(LastPlace),
};

pub const REACT_AGAIN: Key = Key {
    keys: &["."],
    does: "Your last reaction again",
    place: Place::Message,
    on_sheet: None,
    context: LIST_CONTEXT,
    repeats: false,
    action: || Box::new(ReactAgain),
};

pub const GIFS: Key = Key {
    keys: &["mod-shift-g"],
    does: "GIFs",
    place: Place::Writing,
    on_sheet: Some(4),
    context: "Shell",
    repeats: false,
    action: || Box::new(OpenGifs),
};

/// The GIFs' grid only: other grids have keys of their own.
const ON_A_GIF: &str = "Gifs > Grid";

pub const SEND_GIF: Key = Key {
    keys: &["mod-enter"],
    does: "Send the GIF at once",
    place: Place::Writing,
    on_sheet: None,
    context: ON_A_GIF,
    repeats: false,
    action: || Box::new(SendGif),
};

pub const STAR_GIF: Key = Key {
    keys: &["mod-s"],
    does: "Keep the GIF as a favorite, or not",
    place: Place::Writing,
    on_sheet: None,
    context: ON_A_GIF,
    repeats: false,
    action: || Box::new(StarGif),
};

const PICKER_KINDS: [Key; 4] = [
    picker_kind(&["mod-1"], "Emoji and stickers", || {
        Box::new(PickKind { digit: 1 })
    }),
    picker_kind(&["mod-2"], "Emoji", || Box::new(PickKind { digit: 2 })),
    picker_kind(&["mod-3"], "Stickers", || Box::new(PickKind { digit: 3 })),
    picker_kind(&["mod-4"], "GIFs", || Box::new(PickKind { digit: 4 })),
];

const fn picker_kind(
    keys: &'static [&'static str],
    does: &'static str,
    action: fn() -> Box<dyn Action>,
) -> Key {
    Key {
        keys,
        does,
        place: Place::Writing,
        on_sheet: None,
        context: PICKER_CONTEXT,
        repeats: false,
        action,
    }
}

const INTO_GRID: Key = Key {
    keys: &["down"],
    does: "From the search box to what it found",
    place: Place::Lists,
    on_sheet: None,
    context: PICKER_CONTEXT,
    repeats: true,
    action: || Box::new(IntoGrid),
};

const CLOSE_PICKER: Key = Key {
    keys: &["escape"],
    does: "Close",
    place: Place::Lists,
    on_sheet: None,
    context: PICKER_CONTEXT,
    repeats: false,
    action: || Box::new(ClosePicker),
};

pub const PICK: Key = Key {
    repeats: false,
    ..in_grid(&["enter", "space"], "Pick it", || Box::new(grid::Pick))
};

const GRID: [Key; 9] = [
    PICK,
    in_grid(&["up"], "Up", || Box::new(grid::Up)),
    in_grid(&["down"], "Down", || Box::new(grid::Down)),
    in_grid(&["left"], "Left", || Box::new(grid::Left)),
    in_grid(&["right"], "Right", || Box::new(grid::Right)),
    in_grid(&["home"], "The first", || Box::new(grid::First)),
    in_grid(&["end"], "The last", || Box::new(grid::Last)),
    in_grid(&["pageup"], "A page up", || Box::new(grid::PageUp)),
    in_grid(&["pagedown"], "A page down", || Box::new(grid::PageDown)),
];

const fn in_grid(
    keys: &'static [&'static str],
    does: &'static str,
    action: fn() -> Box<dyn Action>,
) -> Key {
    Key {
        keys,
        does,
        place: Place::Lists,
        on_sheet: None,
        context: grid::KEY_CONTEXT,
        repeats: true,
        action,
    }
}

/// Every key, in the order the page shows them.
pub fn all() -> impl Iterator<Item = Key> {
    [LAST_PLACE, REACT_AGAIN, GIFS]
        .into_iter()
        .chain(PICKER_KINDS)
        .chain([SEND_GIF, STAR_GIF, INTO_GRID, CLOSE_PICKER])
        .chain(GRID)
}

pub fn bind_keys(cx: &mut App) {
    held::listen(cx);
    for key in all() {
        let context = KeyBindingContextPredicate::parse(key.context).expect("a context");
        let context = std::rc::Rc::new(context);
        for keys in key.keys.iter().flat_map(|keys| written(keys)) {
            let context = Some(context.clone());
            let bound = KeyBinding::load(&keys, (key.action)(), context, false, None, cx);
            cx.bind_keys([bound.expect("keys")]);
        }
    }
}

/// `keys` with ⌘ and with Ctrl for `mod`: both work on every system, as the older keys do.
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn a_key_does_one_thing_where_it_works_and_has_a_name() {
        let mut taken = HashSet::new();
        for key in all() {
            assert!(!key.does.is_empty() && !key.keys.is_empty());
            for keys in key.keys.iter().flat_map(|k| written(k)) {
                assert!(
                    taken.insert((key.context, keys.clone())),
                    "{keys} does two things in {}",
                    key.context
                );
            }
        }
    }

    #[test]
    fn no_two_keys_have_the_same_turn_on_a_sheet() {
        let mut turns = HashSet::new();
        for key in all() {
            if let Some(turn) = key.on_sheet {
                assert!(
                    turns.insert((format!("{:?}", key.place), turn)),
                    "{}",
                    key.does
                );
            }
        }
    }

    /// Signs that need ⌥ or AltGr on a Norwegian or German keyboard can't be keys here; the
    /// ones there are keys of their own on both, and on a US one.
    #[test]
    fn every_key_can_be_pressed_on_a_norwegian_us_and_german_keyboard() {
        for key in all() {
            for keys in key.keys {
                let last = keys.rsplit('-').next().expect("a key");
                let plain = last.chars().count() > 1
                    || last
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".,".contains(c));
                assert!(plain, "{keys}");
            }
        }
    }

    #[test]
    fn both_command_and_control_are_bound() {
        assert_eq!(written("mod-shift-g"), ["cmd-shift-g", "ctrl-shift-g"]);
        assert_eq!(written("ctrl-tab"), ["ctrl-tab"]);
    }
}
