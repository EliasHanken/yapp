//! Where the keyboard in use has a key. macOS moves the signs of shortcuts to keys you can
//! press without ⌥: ⌘[ is ⌘Ø on a Norwegian keyboard, in every app. GPUI has the system's
//! table, so ours move too. Windows and Linux move none of these: a key there that some
//! keyboards don't have needs another beside it, as Alt+← for Ctrl+[.

use std::collections::HashMap;

use gpui::App;

/// Which sign is at the key of which, on this keyboard.
pub(super) type Moves = HashMap<char, char>;

/// What macOS moves on the keyboard in use: nothing on a US one, and nothing elsewhere.
pub(super) fn here(cx: &App) -> Moves {
    let moves = cx.keyboard_mapper().get_key_equivalents();
    moves.into_iter().flatten().map(|(a, b)| (*a, *b)).collect()
}

/// Where `keys` are with `moves`, if they move.
pub(super) fn moved(keys: &str, moves: &Moves) -> Option<String> {
    moves.get(&sign(keys)?).map(|to| put(keys, *to))
}

/// The one character after ⌘ in `keys`: only shortcuts with ⌘ move.
fn sign(keys: &str) -> Option<char> {
    let after = keys.strip_prefix("mod-").or(keys.strip_prefix("cmd-"))?;
    let last = after.strip_prefix("shift-").unwrap_or(after);
    let mut letters = last.chars();
    letters.next().filter(|_| letters.next().is_none())
}

/// `keys` with `to` as their last character, on ⌘.
fn put(keys: &str, to: char) -> String {
    let mut moved = keys.replacen("mod-", "cmd-", 1);
    moved.pop();
    moved.push(to);
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_norwegian_mac_goes_back_with_a_key_it_has() {
        assert_eq!(sign("mod-["), Some('['));
        assert_eq!(put("mod-[", 'ø'), "cmd-ø");
        assert_eq!(put("cmd-shift-[", 'ø'), "cmd-shift-ø");
    }

    #[test]
    fn only_signs_with_command_move() {
        assert_eq!(sign("alt-["), None);
        assert_eq!(sign("."), None);
        assert_eq!(sign("mod-enter"), None);
        assert_eq!(sign("ctrl-tab"), None);
    }
}
