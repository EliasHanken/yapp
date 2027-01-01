//! Timing someone out on the People page: the card for it comes with the keys, in sight.

use super::*;
use crate::reach_tests::press;
use crate::ui::in_view::place_of_focused;

const CARD: &str = "Time out Person 11";
const MORE: &str = "Actions for Person 11";

/// Someone far down the list, and the keys on their ⋯ button.
fn on_the_last_of_many(p: &mut Page<'_>) {
    let people = (0..12).map(|i| {
        let mut one = member(Role::Member);
        one.user.display_name = format!("Person {i}");
        one
    });
    let people = people.collect();
    p.view.update(p.cx, |p, cx| {
        // What was asked for as it opened is answered by this.
        p._tasks.clear();
        p.pretend_members(people, cx);
    });
    // The list is one stop: End to the last of them, and Tab to what can be done.
    tab_to(p, "People in Gamers");
    p.cx.simulate_keystrokes("end tab");
    assert_eq!(has_keys(p).as_deref(), Some(MORE));
}

fn tab_to(p: &mut Page<'_>, label: &str) {
    for _ in 0..80 {
        p.cx.simulate_keystrokes("tab");
        if has_keys(p).as_deref() == Some(label) {
            return;
        }
    }
    panic!("Tab never reached {label}");
}

fn has_keys(p: &mut Page<'_>) -> Option<String> {
    p.cx.run_until_parked();
    p.focused().and_then(|on| on.label)
}

/// Time out…, picked from the menu with the keys.
fn pick_time_out(p: &mut Page<'_>) {
    press(p.cx, "enter");
    p.cx.run_until_parked();
    let tree = a11y_tree::tree(p.cx);
    let items = tree.with_role("MenuItem");
    let at = (items.iter()).position(|n| n.label.as_deref() == Some("Time out…"));
    p.cx.simulate_keystrokes("home");
    for _ in 0..at.expect("offered") {
        p.cx.simulate_keystrokes("down");
    }
    press(p.cx, "enter");
    p.cx.run_until_parked();
}

#[gpui::test]
fn the_card_says_what_a_time_out_does(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    on_the_last_of_many(&mut p);
    pick_time_out(&mut p);
    a11y_tree::tree(p.cx).explains(&[
        "They can still read, but can't post, react, vote or start conversations until it ends.",
    ]);
}

/// Whether all of what has the keys is seen.
fn is_in_sight(p: &mut Page<'_>) -> bool {
    let area = (p.view).read_with(p.cx, |p, _| p.frame.scroll.bounds());
    let at = p.cx.update(|window, cx| place_of_focused(window, cx));
    at.is_some_and(|at| at.top() >= area.top() && at.bottom() <= area.bottom())
}

#[gpui::test]
fn the_card_opens_with_the_keys_and_all_of_it_in_sight(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    on_the_last_of_many(&mut p);
    pick_time_out(&mut p);
    assert_eq!(has_keys(&mut p).as_deref(), Some(CARD));
    assert!(is_in_sight(&mut p), "down to its buttons");
    // Enter again, as after a menu that was slow to close, times nobody out.
    press(p.cx, "enter");
    assert_eq!(has_keys(&mut p).as_deref(), Some(CARD));
    p.cx.simulate_keystrokes("tab");
    assert_eq!(has_keys(&mut p).as_deref(), Some("5 minutes"));
}

#[gpui::test]
fn its_buttons_come_into_sight_in_the_lowest_window(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    // The card is higher than what is left for the page.
    p.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    on_the_last_of_many(&mut p);
    pick_time_out(&mut p);
    for button in ["Cancel", "Time out"] {
        tab_to(&mut p, button);
        assert!(is_in_sight(&mut p), "{button}");
    }
}

#[gpui::test]
fn the_keys_go_back_to_the_row_as_the_card_goes(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    on_the_last_of_many(&mut p);
    for button in ["Cancel", "Time out"] {
        pick_time_out(&mut p);
        tab_to(&mut p, button);
        press(p.cx, "enter");
        assert_eq!(has_keys(&mut p).as_deref(), Some(MORE), "{button}");
        assert!(!a11y_tree::tree(p.cx).has("Group", CARD), "{button}");
    }
}

/// From elsewhere in the app, at the top of the page.
#[gpui::test]
fn the_card_has_the_keys_when_the_page_opens_for_it(cx: &mut TestAppContext) {
    let mut o = shell(cx, Role::Owner);
    let run = o.shell(|s, window, cx| s.open_run(0, RunPage::People, window, cx));
    let run = run.expect("yours");
    let kim = crate::shell_fixture::person("Kim");
    o.cx.update(|window, cx| {
        run.update(cx, |page, cx| page.start_time_out(kim, true, window, cx));
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(on.and_then(|n| n.label.as_deref()), Some("Time out Kim"));
}
