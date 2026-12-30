//! The lists of people on the People page: a menu whose row goes, people of one name, and a
//! button that goes with the keys on it.

use gpui::{ScrollDelta, ScrollEvent, point};

use super::*;
use crate::reach_tests::press;

fn named(names: impl IntoIterator<Item = (String, String)>) -> Vec<MemberDto> {
    let people = names.into_iter().map(|(name, username)| {
        let mut one = member(Role::Member);
        (one.user.display_name, one.user.username) = (name, username);
        one
    });
    people.collect()
}

fn many() -> Vec<MemberDto> {
    named((0..200).map(|i| (format!("Person {i}"), format!("person{i}"))))
}

fn shows(p: &mut Page<'_>, everyone: Vec<MemberDto>) {
    p.view.update(p.cx, |p, cx| {
        // What was asked for as it opened is answered by this.
        p._tasks.clear();
        p.pretend_members(everyone, cx);
    });
    p.cx.run_until_parked();
}

fn tab_to(p: &mut Page<'_>, label: &str) {
    for _ in 0..60 {
        p.cx.simulate_keystrokes("tab");
        p.cx.run_until_parked();
        if p.focused().and_then(|on| on.label).as_deref() == Some(label) {
            return;
        }
    }
    panic!("Tab never reached {label}");
}

fn has_menu(p: &mut Page<'_>) -> bool {
    p.cx.run_until_parked();
    let drawn = !a11y_tree::tree(p.cx).with_role("Menu").is_empty();
    let open = (p.view).read_with(p.cx, |p, _| p.person_menu.target().is_some());
    assert_eq!(drawn, open, "an open menu is seen");
    open
}

/// What has the keys, and it's in the dialog, so its keys work.
fn has_keys(p: &mut Page<'_>) -> Option<String> {
    p.cx.run_until_parked();
    let page = p.view.read_with(p.cx, |p, _| p.frame.page.clone());
    assert!(p.cx.update(|window, cx| page.contains_focused(window, cx)));
    p.focused().and_then(|on| on.label)
}

#[gpui::test]
fn a_menu_closes_as_its_row_is_scrolled_away(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    shows(&mut p, many());
    tab_to(&mut p, "People in Gamers");
    p.cx.simulate_keystrokes("home down tab");
    assert_eq!(has_keys(&mut p).as_deref(), Some("Actions for Person 1"));
    press(p.cx, "enter");
    assert!(has_menu(&mut p));
    let at = (p.view).read_with(p.cx, |p, _| p.frame.scroll.bounds().center());
    p.cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-4000.0))),
        ..Default::default()
    });
    assert!(!has_menu(&mut p));
    // The keys are back where they were, and go on from there.
    assert_eq!(has_keys(&mut p).as_deref(), Some("Actions for Person 1"));
    p.cx.simulate_keystrokes("down");
    assert_eq!(has_keys(&mut p).as_deref(), Some("People in Gamers"));
    let hidden =
        p.cx.update(|window, cx| p.view.read(cx).lists.hidden(window));
    assert_eq!(hidden, Some(false));
}

#[gpui::test]
fn a_menu_closes_as_whom_its_for_leaves(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    let mut everyone = many();
    shows(&mut p, everyone.clone());
    tab_to(&mut p, "People in Gamers");
    p.cx.simulate_keystrokes("home down tab");
    press(p.cx, "enter");
    assert!(has_menu(&mut p));
    everyone.remove(1);
    shows(&mut p, everyone);
    assert!(!has_menu(&mut p));
    // Not on the next one's button.
    assert_eq!(has_keys(&mut p).as_deref(), Some("People in Gamers"));
}

/// With the mouse, what had the keys before is all there is to give them back to.
#[gpui::test]
fn a_menu_opened_with_the_mouse_leaves_the_keys_in_the_dialog(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    let mut everyone = many();
    shows(&mut p, everyone.clone());
    let first = everyone[0].clone();
    p.view.update_in(p.cx, |p, window, cx| {
        let click = gpui::ClickEvent::default();
        p.person_button_clicked(&first, &click, window, cx);
    });
    assert!(has_menu(&mut p));
    everyone.remove(0);
    shows(&mut p, everyone);
    assert!(!has_menu(&mut p));
    has_keys(&mut p);
}

/// You lose the right to take people out while the keys are on Remove.
#[gpui::test]
fn the_keys_go_to_the_row_as_its_button_goes(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    let everyone = named([("Ann".into(), "ann".into()), ("Bo".into(), "bo".into())]);
    p.view.update(p.cx, |p, _| {
        p.target.private_channel = Some((ChannelId::new(), "staff".into()));
        let inside = everyone.iter().map(|m| m.user.clone()).collect();
        p.channel_members = Some(Remote::Loaded(inside));
    });
    shows(&mut p, everyone);
    tab_to(&mut p, "Remove Ann from #staff");
    p.view.update(p.cx, |p, cx| {
        p.target.standing = Standing::built_in(Role::Member);
        cx.notify();
    });
    assert_eq!(has_keys(&mut p).as_deref(), Some("People in #staff"));
}

/// Two of one name, in a window too narrow for every @name.
#[gpui::test]
fn people_of_one_name_are_told_apart(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    p.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(800.0)));
    let one = |name: &str, username: &str| (name.to_owned(), username.to_owned());
    shows(
        &mut p,
        named([one("Ann", "ann"), one("ann", "ann2"), one("Bo", "bo")]),
    );
    let tree = a11y_tree::tree(p.cx);
    let buttons = tree.with_role("Button").into_iter();
    let names: Vec<_> = buttons.filter_map(|n| n.label.clone()).collect();
    for name in ["Ann (@ann)", "ann (@ann2)", "Bo"] {
        assert!(names.contains(&format!("Actions for {name}")), "{names:?}");
    }
    assert!(p.cx.debug_bounds("username-ann").is_some());
    assert!(p.cx.debug_bounds("username-ann2").is_some());
    assert!(p.cx.debug_bounds("username-bo").is_none());

    // Where a press gives access at once, everyone's shows.
    p.view.update(p.cx, |p, cx| {
        p.target.private_channel = Some((ChannelId::new(), "staff".into()));
        p.channel_members = Some(Remote::Loaded(vec![]));
        cx.notify();
    });
    p.cx.run_until_parked();
    assert!(p.cx.debug_bounds("username-bo").is_some());
}
