//! Every page here with the keys only, and the pages inside them, as [`crate::reach_tests`]
//! has the dialogs.

use super::*;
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
