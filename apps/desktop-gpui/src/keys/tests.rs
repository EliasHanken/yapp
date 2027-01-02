use std::collections::HashSet;
use std::path::Path;

use gpui::KeyContext;
use yapp_client_core::composer::sources::{self as builtins, Builtin};

use super::*;
use crate::palette::Command;

/// The contexts that are ever on one element together; any other is on one of its own. The
/// walk through the dialogs holds this to what's drawn ([`wrong_contexts`]).
const TOGETHER: &[&[&str]] = &[
    &[
        "TextInput",
        "multiline",
        "reports_start",
        "takes_tab",
        "can_undo",
        "can_redo",
        "PageText",
        "Composer",
        "formatting",
        "selected",
    ],
    &["Form", "Picker"],
    &["Form", "ConfirmDialog"],
    &["Form", "Forward"],
    &["Form", "MoveDoc"],
    &["Form", "Search"],
    &["Form", "Paged"],
    &["Form", "SignIn"],
    &["Form", "ScrollKeys"],
    &["Form", "Sounds"],
    &["Requests", "ReadingRequest"],
    &["Tabs", "Toolbar"],
    &["Shell", "InGame"],
];

/// What an element must be to have a context whose keys act on what's lit in it.
const IS: &[(&str, &[&str])] = &[
    (
        crate::ui::grid::KEY_CONTEXT,
        &["Grid", "List", "RadioGroup"],
    ),
    (crate::ui::tabs::KEY_CONTEXT, &["RadioGroup", "TabList"]),
];

fn names_in(context: &KeyContext) -> Vec<String> {
    let entries = context.primary().into_iter().chain(context.secondary());
    entries.map(|e| e.key.to_string()).collect()
}

/// What's wrong with the contexts the keys are in, `role` being what has the focus: the
/// other tests here would be looking at something that isn't so.
pub(crate) fn wrong_contexts(contexts: &[KeyContext], role: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    for names in contexts.iter().map(names_in) {
        let fits = |group: &&&[&str]| names.iter().all(|n| group.contains(&n.as_str()));
        if names.len() > 1 && TOGETHER.iter().find(fits).is_none() {
            wrong.push(format!("{names:?} are on one element, and not in TOGETHER"));
        }
        for (context, roles) in IS {
            // On the bar's buttons, each of which has the focus itself.
            let in_a_bar = names.iter().any(|n| n == crate::ui::toolbar::KEY_CONTEXT);
            if names.iter().any(|n| n == context) && !roles.contains(&role) && !in_a_bar {
                wrong.push(format!("a {role} has the keys of a {context}"));
            }
        }
    }
    wrong
}

/// The names in `predicate`, without what it says of them.
fn names_of(predicate: &str) -> Vec<&str> {
    let names = predicate.split(|c: char| !c.is_alphanumeric() && c != '_');
    names.filter(|n| !n.is_empty()).collect()
}

/// Whether `a` and `b` can both hold on one element: then the one bound last wins, and the
/// other key never works. On two, the inner one's wins, which is as it should be.
fn overlap(a: &str, b: &str) -> bool {
    let own = |p: &str| names_of(p.rsplit('>').next().expect("one at least")).join(" ");
    let around: Vec<KeyContext> = [a, b]
        .iter()
        .flat_map(|p| p.split('>').rev().skip(1))
        .map(|p| KeyContext::parse(p.trim()).expect("a context"))
        .collect();
    let (own_a, own_b) = (own(a), own(b));
    let names: Vec<&str> = own_a.split(' ').chain(own_b.split(' ')).collect();
    let alone = [names.as_slice()];
    let groups = TOGETHER.iter().copied().chain(match own_a == own_b {
        true => alone.to_vec(),
        false => Vec::new(),
    });
    let holds = |predicate: &str, on: &[KeyContext]| {
        let predicate = KeyBindingContextPredicate::parse(predicate).expect("a context");
        predicate.depth_of(on) == Some(on.len())
    };
    groups
        .filter(|group| names.iter().all(|n| group.contains(n)))
        .any(|group| {
            (1..1u32 << group.len()).any(|some| {
                let mut element = KeyContext::default();
                for (i, name) in group.iter().enumerate() {
                    if some & (1 << i) != 0 {
                        element.add(name.to_string());
                    }
                }
                let on: Vec<_> = around.iter().cloned().chain([element]).collect();
                holds(a, &on) && holds(b, &on)
            })
        })
}

#[test]
fn a_key_does_one_thing_where_it_works_and_has_a_name() {
    let mut bound: Vec<(String, Option<&str>, &str)> = Vec::new();
    for key in all() {
        assert!(!key.does.is_empty() && !key.keys.is_empty());
        for (keys, _) in key.actions() {
            for keys in written(keys) {
                for (other, at, does) in &bound {
                    let clash = match (key.context, *at) {
                        (Some(a), Some(b)) => overlap(a, b),
                        (a, b) => a == b,
                    };
                    assert!(
                        !(clash && *other == keys),
                        "{keys} is for {:?} and for {does:?}, in {:?} and {at:?}",
                        key.does,
                        key.context
                    );
                }
                bound.push((keys, key.context, key.does));
            }
        }
    }
}

#[test]
fn contexts_that_can_be_on_one_element_overlap() {
    assert!(overlap("TextInput", "TextInput && multiline"));
    assert!(overlap("Gifs > Grid", "Grid"));
    assert!(overlap("Form", "Paged"));
    assert!(!overlap("Search", "Paged"));
    assert!(!overlap("Shell", "Grid"));
    let (chip, box_) = ("TextInput && reports_start", "TextInput && !reports_start");
    assert!(!overlap(chip, box_));
}

#[test]
fn an_action_goes_on_with_all_its_keys_or_with_none() {
    let mut going_on = std::collections::HashMap::new();
    for key in all() {
        for (_, action) in key.actions() {
            let known = *going_on.entry(action.name()).or_insert(key.goes_on);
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

/// Second keys for one thing that some keyboards don't have as they're written. `[` needs ⌥
/// or AltGr on a Norwegian one: macOS moves it, and elsewhere Alt+← is the one shown. `=` is
/// where + is on a US one.
const SECOND_FOR_SOME: &[&str] = &["mod-[", "="];

/// A sign that needs ⌥ or AltGr somewhere can't be a key there. A picture's + and − have the
/// pinch and the wheel beside them.
#[test]
fn every_key_can_be_pressed_on_a_norwegian_us_and_german_keyboard() {
    let plain = |keys: &str| {
        let last = keys.rsplit('-').next().expect("a key");
        let fine = |c: char| c.is_ascii_alphanumeric() || ".,+".contains(c);
        last.chars().count() != 1 || last.chars().all(fine)
    };
    for key in all() {
        let moves = cfg!(target_os = "macos") && key.shown() == "mod-[";
        assert!(plain(key.shown()) || moves, "{}", key.shown());
        for other in &key.keys[1..] {
            assert!(plain(other) || SECOND_FOR_SOME.contains(other), "{other}");
        }
    }
}

/// The last of each of the keys `action` has now.
fn keys_of(action: &dyn Action, cx: &App) -> Vec<String> {
    let map = cx.key_bindings();
    let map = map.borrow();
    let bound = map.bindings_for_action(action);
    bound
        .filter_map(|b| Some(b.keystrokes().last()?.key().to_owned()))
        .collect()
}

#[gpui::test]
fn another_keyboard_takes_the_moved_keys_along(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let back = crate::ui::way_back::GoBack;
        bind_for(&[('[', 'ø')].into(), cx);
        assert!(keys_of(&back, cx).contains(&"ø".to_owned()));
        rebind(&[('[', 'ö')].into(), cx);
        let now = keys_of(&back, cx);
        assert!(now.contains(&"ö".to_owned()), "{now:?}");
        assert!(!now.contains(&"ø".to_owned()), "{now:?}");
        assert!(now.contains(&"[".to_owned()), "{now:?}");
    });
}

#[test]
fn the_workspaces_digits_are_one_entry_and_go_to_one_each() {
    let digits: Vec<_> = all().filter(|k| k.does.starts_with("Workspace")).collect();
    assert_eq!(digits.len(), 1);
    let goes = digits[0].actions().map(|(keys, action)| {
        let to = action
            .as_any()
            .downcast_ref::<crate::shell::SwitchWorkspace>();
        (keys, to.expect("goes to a workspace").index)
    });
    let goes: Vec<_> = goes.collect();
    assert_eq!((goes[0], goes[8]), (("mod-1", 0), ("mod-9", 8)));
}

#[test]
fn both_command_and_control_are_bound() {
    assert_eq!(written("mod-shift-g"), ["cmd-shift-g", "ctrl-shift-g"]);
    assert_eq!(written("ctrl-tab"), ["ctrl-tab"]);
}

/// The composer's own actions, described in client-core with their keys, and what does the
/// same here.
const THE_COMPOSERS: [(Builtin, Option<Key>); 17] = [
    (builtins::ATTACH, Some(ATTACH)),
    // The picker opens by key on its GIFs only.
    (builtins::INSERT_EMOJI, None),
    (builtins::GIF, Some(GIFS)),
    (builtins::STICKER, None),
    (builtins::MENTION, None),
    (builtins::EDIT_LAST, Some(EDIT_LAST)),
    (builtins::REPLY_LAST, None),
    (builtins::THREAD_LAST, Some(THREAD_ON_LAST)),
    (builtins::OPEN_LATEST_THREAD, None),
    (builtins::GO_TO_MESSAGES, Some(TO_MESSAGES)),
    (builtins::CREATE_POLL, None),
    (builtins::CREATE_EVENT, None),
    (builtins::START_ROOM, None),
    (builtins::START_PRIVATE_ROOM, None),
    (builtins::PLAY_GAME, None),
    (builtins::SEND_LATER, None),
    (builtins::SEND_SILENTLY, None),
];

/// A new one has to be said here to have a key or none.
#[test]
fn the_composers_actions_show_the_keys_that_do_them() {
    for action in builtins::EVERY_BUILTIN {
        let same = THE_COMPOSERS.iter().find(|(listed, _)| *listed == action);
        let (_, key) = same.unwrap_or_else(|| panic!("{}: does a key do it?", action.name));
        let shown = key.as_ref().map(Key::shown);
        assert_eq!(action.keys, shown, "{}", action.name);
    }
}

/// The keys that work wherever you are and do what ⌘K has no row for.
const NOT_IN_THE_SEARCH: &[&str] = &[
    "Find anything, do anything",
    "Actions for what you write",
    "Back to where you came from",
    "Undo what you just did",
    "Workspace 1 to 9",
    "Quit YAPP",
    "Channel above",
    "Channel below",
    "Unread channel above",
    "Unread channel below",
    "Mark this channel as read",
    "The last place you were, and back",
    "Voice message",
    "The right-click menu",
    "The next thing",
    "The thing before",
    // It finds the panels by their names.
    "The next tab, in a channel with panels",
    "The tab before, in a channel with panels",
    "Close one thing",
];

/// So a new key can't be left out of the row that does the same.
#[test]
fn a_key_is_beside_its_action_in_the_search_or_has_none_there() {
    let rows = Command::ALL.into_iter().filter_map(Command::keys);
    let anywhere = |k: &&Key| k.action.is_some() && matches!(k.context, None | Some("Shell"));
    let composers = THE_COMPOSERS.iter().filter_map(|(_, key)| key.as_ref());
    let composers = composers.filter(anywhere).map(Key::shown);
    let shown: HashSet<_> = rows.chain(composers).collect();
    let mut missing: Vec<_> = all()
        .filter(anywhere)
        .filter(|k| !shown.contains(k.shown()))
        .map(|k| k.does)
        .collect();
    let mut expected = NOT_IN_THE_SEARCH.to_vec();
    missing.sort();
    expected.sort();
    assert_eq!(missing, expected);
}

#[gpui::test]
fn the_key_shown_for_going_back_is_one_you_can_press(cx: &mut gpui::TestAppContext) {
    let here = cx.update(|cx| BACK.here(cx));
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
            // Git gives Windows its own line ends.
            let source = std::fs::read_to_string(&path).expect("a source file");
            let source = source.replace("\r\n", "\n");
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
