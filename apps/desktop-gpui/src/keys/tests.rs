use std::collections::HashSet;
use std::path::Path;

use yapp_client_core::composer::sources as builtins;

use super::*;

#[test]
fn a_key_does_one_thing_where_it_works_and_has_a_name() {
    let mut taken = HashSet::new();
    for key in all() {
        assert!(!key.does.is_empty() && !key.keys.is_empty());
        if key.action.is_none() {
            continue;
        }
        for keys in key.keys.iter().flat_map(|k| written(k)) {
            let at = key.context;
            assert!(
                taken.insert((at, keys.clone())),
                "{keys} does two things in {at:?}"
            );
        }
    }
}

#[test]
fn an_action_goes_on_with_all_its_keys_or_with_none() {
    let mut going_on = std::collections::HashMap::new();
    for key in all() {
        if let Some(action) = key.action {
            let known = *going_on.entry(action().name()).or_insert(key.goes_on);
            assert_eq!(known, key.goes_on, "{}", key.does);
        }
    }
}

#[test]
fn a_sheet_has_a_turn_for_each_of_its_keys_and_eight_at_most() {
    let mut turns = HashSet::new();
    for key in all() {
        if let Some((sheet, turn)) = key.sheet {
            assert!((1..=8).contains(&turn), "{}", key.does);
            assert!(turns.insert((sheet, turn)), "{}", key.does);
        }
    }
}

/// A sign that needs ⌥ or AltGr somewhere can't be a key there. `[` is one: macOS moves it,
/// and elsewhere it isn't the one shown. A picture's + and − have the pinch and the wheel
/// beside them.
#[test]
fn every_key_can_be_pressed_on_a_norwegian_us_and_german_keyboard() {
    for key in all() {
        let last = key.shown().rsplit('-').next().expect("a key");
        let plain = last.chars().count() != 1
            || last
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".,+".contains(c));
        let moves = cfg!(target_os = "macos") && key.shown() == "mod-[";
        assert!(plain || moves, "{}", key.shown());
    }
}

#[test]
fn both_command_and_control_are_bound() {
    assert_eq!(written("mod-shift-g"), ["cmd-shift-g", "ctrl-shift-g"]);
    assert_eq!(written("ctrl-tab"), ["ctrl-tab"]);
}

/// The composer's own actions are described in client-core, their keys with them.
#[test]
fn the_composers_actions_show_the_keys_that_do_them() {
    for (action, key) in [
        (builtins::ATTACH, ATTACH),
        (builtins::THREAD_LAST, THREAD_ON_LAST),
        (builtins::GO_TO_MESSAGES, TO_MESSAGES),
    ] {
        assert_eq!(action.keys, Some(key.shown()), "{}", action.name);
    }
}

#[gpui::test]
fn the_key_shown_for_going_back_is_one_you_can_press(cx: &mut gpui::TestAppContext) {
    let here = cx.update(|cx| BACK_TO_ACTIVITY.here(cx));
    let expected = if cfg!(target_os = "macos") {
        "cmd-["
    } else {
        "alt-left"
    };
    assert_eq!(here, expected, "no layout moves it in a test");
    assert!(gpui::Keystroke::parse(expected).is_ok());
}

/// Lines of `source` before its tests that write a key down: bind one, or name one with a
/// modifier or for a hint.
fn written_down(source: &str) -> Vec<(usize, &str)> {
    // A file of tests is only named here; an inline module goes to the end.
    let inline = |at: &usize| {
        source[*at..]
            .lines()
            .nth(1)
            .is_some_and(|l| l.ends_with('{'))
    };
    let end = (source.match_indices("#[cfg(test)]\nmod ").map(|(at, _)| at)).find(inline);
    let hints = [
        "shortcut(\"",
        "shortcut::label(\"",
        "keycap(\"",
        "key_hint(\"",
    ];
    let modifiers = ["\"mod-", "\"cmd-", "\"ctrl-", "\"alt-", "\"shift-"];
    source[..end.unwrap_or(source.len())]
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .filter(|(_, line)| {
            let names = |what: &[&str]| what.iter().any(|w| line.contains(w));
            line.contains("KeyBinding::")
                || names(&modifiers)
                || (names(&hints) && !line.contains("aria_label(\""))
        })
        .collect()
}

fn look(dir: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("a source folder") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).expect("a name");
        // This table, how keys are spelled, and tests.
        if ["keys.rs", "keys", "shortcut.rs"].contains(&name) && !path.ends_with("roles/keys.rs")
            || name.contains("test")
        {
            continue;
        }
        if path.is_dir() {
            look(&path, found);
        } else if name.ends_with(".rs") {
            let source = std::fs::read_to_string(&path).expect("a source file");
            let lines = written_down(&source).into_iter();
            found.extend(lines.map(|(i, line)| format!("{}:{}: {line}", path.display(), i + 1)));
        }
    }
}

#[test]
fn keys_are_written_down_in_the_table_only() {
    let mut found = Vec::new();
    look(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(
        found.is_empty(),
        "give them an entry in keys/table.rs: {found:#?}"
    );
}

#[test]
fn the_search_for_keys_finds_them() {
    let source = "KeyBinding::new(\"x\")\n// \"mod-k\"\nlet k = \"mod-k\";\nhint.shortcut(\"e\")\n\
                  #[cfg(test)]\nmod tests {\n    KeyBinding::new()\n}";
    let lines: Vec<usize> = written_down(source).into_iter().map(|(i, _)| i).collect();
    assert_eq!(lines, [0, 2, 3]);
}
