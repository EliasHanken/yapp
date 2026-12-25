//! A key combination in words, for tooltips and hints: "⌘K" on macOS, "Ctrl+K"
//! elsewhere. Combinations are written as GPUI writes key bindings, with `mod` for the
//! platform's command key: `"mod-k"`, `"mod-shift-z"`, `"alt-up"`, `"escape"`.

/// `keys` in words for this platform.
pub fn label(keys: &str) -> String {
    label_for(keys, names_are_mac())
}

/// `keys` as a screen reader should say them: "Command S", "Control Shift G".
pub fn spoken(keys: &str) -> String {
    spoken_for(keys, names_are_mac())
}

fn spoken_for(keys: &str, mac: bool) -> String {
    let word = |key: &str| {
        let mut letters = key.chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string());
        first.unwrap_or_default() + letters.as_str()
    };
    let words = keys.split('-').map(|key| match (key, mac) {
        ("mod" | "cmd", true) => "Command".to_owned(),
        ("mod" | "ctrl", _) => "Control".to_owned(),
        ("alt", true) => "Option".to_owned(),
        (".", _) => "Period".to_owned(),
        (key, _) => word(key),
    });
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(not(test))]
fn names_are_mac() -> bool {
    cfg!(target_os = "macos")
}

#[cfg(test)]
fn names_are_mac() -> bool {
    testing::MAC.get()
}

/// Test support: a layout must hold with both kinds of names, as "Ctrl+J" takes more room
/// than "⌘J".
#[cfg(test)]
pub(crate) mod testing {
    use std::cell::Cell;

    thread_local! {
        pub(super) static MAC: Cell<bool> = const { Cell::new(cfg!(target_os = "macos")) };
    }

    /// Do `test` with keys named as on macOS, then as on Windows and Linux.
    pub(crate) fn with_both_names<T>(cx: &mut T, test: impl Fn(&mut T)) {
        for mac in [true, false] {
            MAC.set(mac);
            test(cx);
        }
        MAC.set(cfg!(target_os = "macos"));
    }
}

/// `keys` in words for macOS (`mac`) or for Windows and Linux.
fn label_for(keys: &str, mac: bool) -> String {
    let mut parts: Vec<&str> = keys.split('-').collect();
    // "-" and "mod--" are the minus key: splitting leaves two empty parts at the end.
    if keys == "-" || keys.ends_with("--") {
        parts.truncate(parts.len() - 2);
        parts.push("-");
    }
    let Some((key, modifiers)) = parts.split_last() else {
        return String::new();
    };
    // macOS lists its modifiers in a fixed order, as its menus do.
    let order = ["ctrl", "alt", "shift", "mod"];
    let mut held: Vec<&str> = modifiers
        .iter()
        .map(|m| if *m == "cmd" { "mod" } else { *m })
        .collect();
    if mac {
        held.sort_by_key(|m| order.iter().position(|o| o == m));
    }
    let mut words: Vec<String> = held.iter().map(|m| modifier(m, mac).to_owned()).collect();
    words.push(key_name(key, mac));
    words.join(if mac { "" } else { "+" })
}

fn modifier(name: &str, mac: bool) -> &str {
    match (name, mac) {
        ("mod", true) => "⌘",
        ("mod", false) => "Ctrl",
        ("ctrl", true) => "⌃",
        ("ctrl", false) => "Ctrl",
        ("alt", true) => "⌥",
        ("alt", false) => "Alt",
        ("shift", true) => "⇧",
        ("shift", false) => "Shift",
        (other, _) => other,
    }
}

fn key_name(key: &str, mac: bool) -> String {
    let named = match (key, mac) {
        ("up", _) => "↑",
        ("down", _) => "↓",
        ("left", _) => "←",
        ("right", _) => "→",
        ("enter", true) => "↵",
        ("enter", false) => "Enter",
        ("escape", _) => "Esc",
        ("space", _) => "Space",
        ("tab", _) => "Tab",
        ("backspace", true) => "⌫",
        ("backspace", false) => "Backspace",
        (other, _) => return other.to_uppercase(),
    };
    named.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_key_is_a_symbol_on_macos_and_ctrl_elsewhere() {
        assert_eq!(label_for("mod-k", true), "⌘K");
        assert_eq!(label_for("mod-k", false), "Ctrl+K");
        assert_eq!(label_for("cmd-,", true), "⌘,");
        assert_eq!(label_for("mod-,", false), "Ctrl+,");
    }

    #[test]
    fn macos_orders_its_modifiers_as_its_menus_do() {
        assert_eq!(label_for("mod-shift-z", true), "⇧⌘Z");
        assert_eq!(label_for("shift-alt-ctrl-mod-x", true), "⌃⌥⇧⌘X");
        assert_eq!(label_for("mod-shift-z", false), "Ctrl+Shift+Z");
        assert_eq!(label_for("alt-shift-down", false), "Alt+Shift+↓");
    }

    #[test]
    fn a_minus_by_itself_is_the_minus_key() {
        for mac in [true, false] {
            assert_eq!(label_for("-", mac), "-");
            assert_eq!(label_for("+", mac), "+");
        }
    }

    #[test]
    fn named_keys_are_spelled_out() {
        assert_eq!(label_for("escape", true), "Esc");
        assert_eq!(label_for("enter", true), "↵");
        assert_eq!(label_for("enter", false), "Enter");
        assert_eq!(label_for("alt-up", true), "⌥↑");
        assert_eq!(label_for("mod--", false), "Ctrl+-");
    }

    #[test]
    fn a_screen_reader_gets_words_and_no_signs() {
        assert_eq!(spoken_for("mod-s", true), "Command S");
        assert_eq!(spoken_for("mod-shift-g", false), "Control Shift G");
        assert_eq!(spoken_for("ctrl-tab", true), "Control Tab");
        assert_eq!(spoken_for(".", true), "Period");
        assert_eq!(spoken_for("enter", false), "Enter");
    }

    #[test]
    fn nothing_spells_nothing() {
        assert_eq!(label_for("", true), "");
    }
}
