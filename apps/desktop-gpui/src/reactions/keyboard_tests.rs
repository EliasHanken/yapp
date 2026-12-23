//! Reacting with the keys only: E, the quick emoji under the message, and the full picker
//! behind them.

use gpui::TestAppContext;
use yapp_domain::Role;

use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// #general with two messages, the keys on the first.
fn on_the_first(cx: &mut TestAppContext) -> Opened<'_> {
    let home = workspace("Home", Role::Owner, &["general"]);
    let general = home.channels[0].id;
    let mira = person("Mira");
    let said = [(1, "cake?"), (2, "or pie?")];
    let said = said.map(|(n, body)| message(general, n, &mira, body));
    let mut o = open(cx, vec![home], said.to_vec());
    o.bring_to_front();
    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    o.cx.simulate_keystrokes("up");
    assert_eq!(on(&mut o), "Mira, cake?");
    o
}

/// What the keys are on: a message by who said what.
fn on(o: &mut Opened<'_>) -> String {
    let tree = a11y_tree::tree(o.cx);
    let key = tree.active.or(tree.focus);
    let node = (tree.nodes.into_iter()).find(|n| Some(&n.key) == key.as_ref());
    let name = node.and_then(|n| n.label.or(n.placeholder));
    let name = name.unwrap_or_default();
    match ["cake?", "or pie?"]
        .iter()
        .find(|said| name.contains(**said))
    {
        Some(said) => format!("Mira, {said}"),
        None => name,
    }
}

fn walk(o: &mut Opened<'_>, keys: &[&str]) -> Vec<String> {
    (keys.iter())
        .map(|key| {
            o.cx.simulate_keystrokes(key);
            on(o)
        })
        .collect()
}

/// The emoji asked for last. (The reaction itself can't arrive: nothing is connected.)
fn asked_for(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| s.last_reaction.as_ref().map(|e| e.to_string()))
}

fn quick_open(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.quick_reactions.is_open())
}

#[gpui::test]
fn e_puts_the_keys_on_the_quick_emoji_and_the_arrows_move_them(cx: &mut TestAppContext) {
    let mut o = on_the_first(cx);
    assert_eq!(
        walk(
            &mut o,
            &["e", "right", "right", "left", "end", "left", "home"]
        ),
        [
            "React with 👍",
            "React with ❤️",
            "React with 😂",
            "React with ❤️",
            "Close",
            "More emoji",
            "React with 👍"
        ]
    );
}

#[gpui::test]
fn enter_reacts_and_goes_back_to_the_message(cx: &mut TestAppContext) {
    let mut o = on_the_first(cx);
    walk(&mut o, &["e", "right"]);
    // Held down, it isn't the message's Enter next.
    o.hold("enter", 3);
    assert_eq!(asked_for(&mut o).as_deref(), Some("❤️"));
    assert!(!quick_open(&mut o));
    assert_eq!(on(&mut o), "Mira, cake?");
}

#[gpui::test]
fn escape_closes_them_and_goes_back_to_the_message(cx: &mut TestAppContext) {
    let mut o = on_the_first(cx);
    walk(&mut o, &["e", "right"]);
    assert_eq!(walk(&mut o, &["escape"]), ["Mira, cake?"]);
    assert!(!quick_open(&mut o));
    assert_eq!(asked_for(&mut o), None);
    assert_eq!(walk(&mut o, &["e", "end", "enter"])[2], "Mira, cake?");
    assert!(!quick_open(&mut o), "the button at the end closes them too");
}

/// The full picker, from the first message.
fn in_the_picker(cx: &mut TestAppContext) -> Opened<'_> {
    let mut o = on_the_first(cx);
    walk(&mut o, &["e", "end", "left"]);
    o.press("enter");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Emoji)));
    o
}

#[gpui::test]
fn the_full_picker_reacts_to_the_same_message_and_goes_back_to_it(cx: &mut TestAppContext) {
    let mut o = in_the_picker(cx);
    o.cx.simulate_input("pizza");
    walk(&mut o, &["down"]);
    o.press("enter");
    assert_eq!(asked_for(&mut o).as_deref(), Some("🍕"));
    assert!(o.shell(|s, _, _| !s.has_modal()));
    assert_eq!(on(&mut o), "Mira, cake?");
}

#[gpui::test]
fn escape_in_the_full_picker_goes_back_to_the_message(cx: &mut TestAppContext) {
    let mut o = in_the_picker(cx);
    assert_eq!(walk(&mut o, &["escape"]), ["Mira, cake?"]);
    assert!(o.shell(|s, _, _| !s.has_modal()));
    assert_eq!(asked_for(&mut o), None);
}

#[gpui::test]
fn opened_with_the_mouse_they_leave_the_keys_where_they_were(cx: &mut TestAppContext) {
    let mut o = on_the_first(cx);
    let writing = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            gpui::Focusable::focus_handle(s.composer.input.read(cx), cx).is_focused(window)
        })
    };
    o.shell(|s, window, cx| {
        let first = s.list.as_mut().and_then(|l| l.row(0)).expect("a message");
        s.focus_composer(window, cx);
        let pane = ComposeTarget::Channel;
        s.toggle_quick_reactions(pane, first.local_id, false, window, cx);
    });
    assert!(quick_open(&mut o) && writing(&mut o));
    o.shell(|s, window, cx| s.close_quick_reactions(window, cx));
    assert!(writing(&mut o));
}

#[gpui::test]
fn leaving_the_channel_leaves_none_open(cx: &mut TestAppContext) {
    let mut o = on_the_first(cx);
    walk(&mut o, &["e"]);
    o.shell(|s, _, cx| s.leave_place(cx));
    assert!(!quick_open(&mut o));
}
