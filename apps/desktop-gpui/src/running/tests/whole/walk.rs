//! Every page here with the keys only, and the pages inside them, as [`crate::reach_tests`]
//! has the dialogs.

use std::cell::Cell;
use std::rc::Rc;

use super::*;
use crate::at_rest;
use crate::paged::leaving::testing::escape_from_each_field;
use crate::reach_tests::wrongs;
use crate::role_look::tests::{a_role, built_ins};

/// The keys on the page, as when it opens.
fn from_the_top(p: &mut Page<'_>) {
    let view = p.view.clone();
    p.cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
}

#[gpui::test]
fn every_page_can_be_walked(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    p.pretend_look();
    p.view.update(p.cx, |p, cx| {
        let roles = [Role::Owner, Role::Admin, Role::Member];
        p.pretend_members(roles.map(member).to_vec(), cx);
        let apps = p.setup.apps.clone().expect("the owner's");
        apps.update(cx, |page, cx| page.pretend_installed(cx));
        let roles = p.setup.roles.clone().expect("the owner's");
        let all = [a_role("Host", &[])].into_iter().chain(built_ins());
        roles.update(cx, |page, cx| page.pretend_loaded(all.collect(), cx));
    });
    let mut wrong = Vec::new();
    for tab in RunPage::GROUPS.concat() {
        p.view.update(p.cx, |p, cx| p.select_tab(tab, cx));
        from_the_top(&mut p);
        wrong.extend(wrongs(p.cx).iter().map(|w| format!("{tab:?}: {w}")));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn a_role_and_a_new_one_can_be_walked(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Roles);
    let roles = p.view.read_with(p.cx, |p, _| p.setup.roles.clone());
    let roles = roles.expect("the owner's");
    let all: Vec<_> = [a_role("Host", &[])]
        .into_iter()
        .chain(built_ins())
        .collect();
    roles.update(p.cx, |page, cx| page.pretend_loaded(all, cx));
    for new in [false, true] {
        roles.update(p.cx, |page, cx| match new {
            false => page.pretend_open_first(cx),
            true => page.pretend_open_new(cx),
        });
        from_the_top(&mut p);
        let inside = p.view.read_with(p.cx, |p, cx| p.inner_page(cx));
        assert!(inside.is_some());
        assert_eq!(wrongs(p.cx), Vec::<String>::new(), "{inside:?}");
    }
}

#[gpui::test]
fn the_sounds_and_adding_one_can_be_walked(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Sounds);
    let sounds = p.view.read_with(p.cx, |p, _| p.setup.sounds.clone());
    let sounds = sounds.expect("the owner's");
    for adding in [false, true] {
        sounds.update(p.cx, |page, cx| sounds::tests::fill_in(page, adding, cx));
        p.cx.run_until_parked();
        let inside = p.view.read_with(p.cx, |p, cx| p.inner_page(cx));
        assert_eq!(inside.is_some(), adding);
        from_the_top(&mut p);
        assert_eq!(wrongs(p.cx), Vec::<String>::new(), "{inside:?}");
    }
}

#[gpui::test]
fn every_page_rests(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    at_rest::watch(&p.view, p.cx);
    p.pretend_look();
    p.view.update(p.cx, |p, cx| {
        p.pretend_members([Role::Owner, Role::Member].map(member).to_vec(), cx);
        let apps = p.setup.apps.clone().expect("the owner's");
        apps.update(cx, |page, cx| page.pretend_installed(cx));
        let roles = p.setup.roles.clone().expect("the owner's");
        roles.update(cx, |page, cx| page.pretend_loaded(built_ins(), cx));
    });
    let mut wrong = Vec::new();
    for tab in RunPage::GROUPS.concat() {
        p.view.update(p.cx, |p, cx| p.select_tab(tab, cx));
        wrong.extend(at_rest::wrongs(p.cx, &format!("running it, {tab:?}"), &[]));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Enough people for the page to have a search.
fn many() -> Vec<MemberDto> {
    (0..9).map(|_| member(Role::Member)).collect()
}

#[gpui::test]
fn escape_in_any_field_closes_the_page(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    p.view.update(p.cx, |p, cx| p.pretend_members(many(), cx));
    let closed = Rc::new(Cell::new(0));
    let (count, view) = (closed.clone(), p.view.clone());
    p.cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &RunEvent, _| {
            if matches!(event, RunEvent::Dismiss) {
                count.set(count.get() + 1);
            }
        })
        .detach();
    });
    let (mut all, mut kept) = (Vec::new(), Vec::new());
    for tab in RunPage::GROUPS.concat() {
        p.view.update(p.cx, |p, cx| p.select_tab(tab, cx));
        from_the_top(&mut p);
        let (fields, stay) = escape_from_each_field(p.cx, &closed);
        kept.extend(stay.iter().map(|name| format!("{tab:?}: {name}")));
        all.extend(fields);
    }
    for field in ["Find a page", "Search people", "Name"] {
        assert!(all.iter().any(|name| name == field), "{field} in {all:?}");
    }
    assert!(kept.is_empty(), "{kept:#?}");
}

#[gpui::test]
fn escape_drops_a_search_for_people_first(cx: &mut TestAppContext) {
    let mut o = shell(cx, Role::Owner);
    let run = o.shell(|s, window, cx| s.open_run(0, RunPage::People, window, cx));
    let run = run.expect("open");
    run.update(o.cx, |p, cx| p.pretend_members(many(), cx));
    o.tab_to("Search people");
    o.cx.simulate_input("kim");
    o.cx.simulate_keystrokes("escape");
    let typed = run.read_with(o.cx, |p, cx| p.finding.typed.read(cx).text().to_owned());
    assert_eq!(typed, "");
    assert!(o.shell(|s, _, _| s.run_panel().is_some()), "still open");
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.has_modal()));
}
