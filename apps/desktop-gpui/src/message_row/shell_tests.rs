//! A message's menu inside the shell: whatever opened it, it has the keys while it's open,
//! and they're back where they were after it.

use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext};
use yapp_domain::{Role, Standing};

use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::shell_fixture::{COVERS, Opened, message, open, person, workspace};

/// General with `count` messages Mira wrote, and the keys in the composer.
fn general(cx: &mut TestAppContext, count: i64) -> Opened<'_> {
    let home = workspace("Home", Role::Owner, &["general"]);
    let general = home.channels[0].id;
    let mira = person("Mira");
    let said = (1..=count).map(|n| message(general, n, &mira, &format!("message {n}")));
    let mut o = open(cx, vec![home.clone()], said.collect());
    o.shell(|s, window, cx| {
        // So there's more in the menu than Copy text.
        s.client
            .pretend_all_to_run(home.id, Standing::before_roles(Role::Owner));
        s.left_at.details_open = false;
        s.focus_composer_of(ComposeTarget::Channel, window, cx);
    });
    assert!(writing(&mut o, ComposeTarget::Channel), "to begin with");
    o
}

/// Whether the keys are in `pane`'s composer.
fn writing(o: &mut Opened<'_>, pane: ComposeTarget) -> bool {
    o.shell(|s, window, cx| {
        let input = &s.composer(pane).expect("a composer").input;
        gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window)
    })
}

/// Where the text of the newest message is.
fn newest(o: &mut Opened<'_>) -> Point<Pixels> {
    (o.cx.debug_bounds("text-1").expect("drawn")).center()
}

fn right_click(o: &mut Opened<'_>, at: Point<Pixels>) {
    let none = Modifiers::none();
    o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    o.cx.run_until_parked();
}

/// The open menus' names.
fn menus(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let menus = tree.with_role("Menu").into_iter();
    menus.filter_map(|m| m.label.clone()).collect()
}

/// The menu item the keys are on.
fn on(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let key = tree.active.clone()?;
    (tree.nodes.iter().find(|n| n.key == key)).and_then(|n| n.label.clone())
}

#[gpui::test]
fn a_right_clicked_messages_menu_has_the_keys_until_it_closes(cx: &mut TestAppContext) {
    let mut o = general(cx, 2);
    let at = newest(&mut o);
    right_click(&mut o, at);
    assert_eq!(menus(&mut o), ["Message"]);
    assert_eq!(on(&mut o), None, "nothing lit until a key says so");
    for (key, lit) in [
        ("down", "Copy text"),
        ("down", "Report…"),
        ("up", "Copy text"),
    ] {
        o.cx.simulate_keystrokes(key);
        assert_eq!(on(&mut o).as_deref(), Some(lit), "{key}");
    }

    o.cx.simulate_keystrokes("escape");
    assert_eq!(menus(&mut o), [""; 0]);
    assert!(writing(&mut o, ComposeTarget::Channel), "after Escape");

    right_click(&mut o, at);
    o.cx.simulate_keystrokes("down enter");
    o.cx.run_until_parked();
    let copied = o.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("message 2"));
    assert_eq!(menus(&mut o), [""; 0]);
    assert!(writing(&mut o, ComposeTarget::Channel), "after a choice");
}

#[gpui::test]
fn a_press_elsewhere_closes_it_and_a_second_right_click_moves_it(cx: &mut TestAppContext) {
    let mut o = general(cx, 2);
    let at = newest(&mut o);
    let first = (o.cx.debug_bounds("text-0").expect("drawn")).center();
    right_click(&mut o, first);
    right_click(&mut o, at);
    assert_eq!(menus(&mut o), ["Message"], "the other row's alone");
    let outside = o.cx.debug_bounds("text-0").expect("drawn").origin;
    o.cx.simulate_click(outside, Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(menus(&mut o), [""; 0]);
}

#[gpui::test]
fn the_message_lists_own_key_opens_it_and_has_the_keys_again(cx: &mut TestAppContext) {
    let mut o = general(cx, 2);
    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    let list_has_the_keys = |o: &mut Opened<'_>| {
        o.shell(|s, window, _| {
            let rows = s.rows_focus(ComposeTarget::Channel);
            rows.is_some_and(|rows| rows.is_focused(window))
        })
    };
    for closes in ["escape", "down enter"] {
        o.cx.simulate_keystrokes("m");
        assert_eq!(menus(&mut o), ["Message"]);
        assert!(!list_has_the_keys(&mut o));
        o.cx.simulate_keystrokes(closes);
        o.cx.run_until_parked();
        assert_eq!(menus(&mut o), [""; 0], "{closes}");
        assert!(list_has_the_keys(&mut o), "after {closes}");
    }
}

/// Out of sight it would still take what you type.
#[gpui::test]
fn the_menu_of_a_message_scrolled_out_of_sight_closes(cx: &mut TestAppContext) {
    let mut o = general(cx, 200);
    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    o.cx.simulate_keystrokes("m");
    assert_eq!(menus(&mut o), ["Message"]);
    o.shell(|s, _, cx| {
        let list = s.list.as_ref().expect("the channel's");
        list.state.scroll_to(gpui::ListOffset::default());
        cx.notify();
    });
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.row_menu.target().is_none()));
    let list = o.shell(|s, window, _| {
        let rows = s.rows_focus(ComposeTarget::Channel);
        rows.is_some_and(|rows| rows.is_focused(window))
    });
    assert!(list, "the list has the keys again");
}

/// Opened by their keys while the menu is there. (A picture is opened with a click, which
/// closes the menu.)
#[gpui::test]
fn it_isnt_left_over_what_covers_the_window(cx: &mut TestAppContext) {
    let mut o = general(cx, 2);
    let at = newest(&mut o);
    let by_key = COVERS.into_iter().filter(|c| c.0 != "the image viewer");
    for (what, cover) in by_key {
        right_click(&mut o, at);
        assert_eq!(menus(&mut o), ["Message"], "before {what}");
        o.shell(cover);
        assert_eq!(menus(&mut o), [""; 0], "over {what}");
        o.shell(|s, window, cx| s.leave_modal(window, cx));
        assert!(writing(&mut o, ComposeTarget::Channel), "after {what}");
    }
}
