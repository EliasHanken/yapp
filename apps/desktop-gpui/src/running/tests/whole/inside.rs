//! A role is a page inside Roles: the header leads back from it, and so does what else
//! should. The window does this for every page that has others in it (`crate::paged`).

use gpui::{MouseButton, NavigationDirection, Pixels, Point, point};

use super::*;
use crate::back_key;
use crate::paged::find::{self, Found};
use crate::paged::{GoBack, KEY_CONTEXT};
use crate::role_look::tests::{a_role, built_ins};

/// The Roles page of the owner, with the role called `name` first and enough others to
/// scroll through.
fn roles<'a>(cx: &'a mut TestAppContext, name: &str) -> Page<'a> {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Roles);
    let others = (0..20).map(|i| a_role(&format!("Team {i}"), &[]));
    let all = [a_role(name, &[])].into_iter().chain(others);
    p.arrive(all.chain(built_ins()).collect());
    p
}

impl Page<'_> {
    fn on_roles(
        &mut self,
        act: impl FnOnce(&mut roles::RolesPage, &mut Context<roles::RolesPage>),
    ) {
        let page = self.view.read_with(self.cx, |p, _| p.setup.roles.clone());
        page.expect("theirs").update(self.cx, act);
        self.cx.run_until_parked();
    }

    fn arrive(&mut self, all: Vec<RoleDto>) {
        self.on_roles(|page, cx| page.pretend_loaded(all, cx));
    }

    fn open_the_first(&mut self) {
        self.on_roles(|page, cx| page.pretend_open_first(cx));
        assert!(self.inside().is_some(), "a role is open");
    }

    fn inside(&mut self) -> Option<SharedString> {
        self.view.read_with(self.cx, |p, cx| p.inner_page(cx))
    }

    fn go_back(&mut self) {
        self.view.update(self.cx, |p, cx| p.go_back(cx));
        self.cx.run_until_parked();
    }

    fn has_keys(&mut self) -> Option<String> {
        self.focused()?.label
    }
}

#[gpui::test]
fn the_header_says_where_you_are_and_leads_back(cx: &mut TestAppContext) {
    let mut p = roles(cx, "Host");
    assert!(p.cx.debug_bounds("run-back").is_none(), "on the list");
    p.open_the_first();
    let tree = a11y_tree::tree(p.cx);
    assert!(tree.has("Button", "Back to Roles") && tree.has("Heading", "Host"));
    let buttons = tree.with_role("Button");
    assert!(buttons.iter().all(|b| b.label.is_some()), "{buttons:?}");

    let at = p.cx.debug_bounds("run-back").expect("the way back");
    p.cx.simulate_click(at.center(), Default::default());
    p.cx.run_until_parked();
    assert_eq!(p.inside(), None);
    assert!(!a11y_tree::tree(p.cx).has("Button", "Back to Roles"));
    // On the role you came from, so ↓ goes on to the next.
    assert_eq!(p.has_keys().as_deref(), Some("Host, 0 people"));
}

#[gpui::test]
fn the_keys_the_mouse_and_its_entry_go_back_too(cx: &mut TestAppContext) {
    let mut p = roles(cx, "Host");
    // As on a Norwegian Mac, which this may not be.
    (p.cx).update(|_, cx| back_key::bind_to("cmd-ø", &GoBack, KEY_CONTEXT, cx));
    let here = p.cx.update(|_, cx| back_key::here(cx));
    for keys in ["cmd-[", "ctrl-[", "cmd-ø", &here] {
        p.open_the_first();
        p.cx.simulate_keystrokes(keys);
        assert_eq!(p.inside(), None, "{keys}");
        // Nothing to go back to: nothing happens.
        p.cx.simulate_keystrokes(keys);
    }

    p.open_the_first();
    let at = p.cx.debug_bounds("run-close").unwrap().center();
    let button = MouseButton::Navigate(NavigationDirection::Back);
    p.cx.simulate_mouse_down(at, button, Default::default());
    assert_eq!(p.inside(), None, "the mouse");

    p.open_the_first();
    p.view.update(p.cx, |p, cx| p.go_to(RunPage::Roles, cx));
    assert_eq!(p.inside(), None, "its own entry");
}

/// While you type, too: Alt+← goes back where it's the back key, and is left alone on macOS,
/// where it moves by a word.
#[gpui::test]
fn alt_left_goes_back_from_a_text_box_but_not_on_macos(cx: &mut TestAppContext) {
    let mut p = roles(cx, "Host");
    p.open_the_first();
    let page = p
        .view
        .read_with(p.cx, |p, _| p.setup.roles.clone())
        .unwrap();
    let name = page.read_with(p.cx, |page, cx| page.name_field(cx));
    p.cx.update(|window, cx| window.focus(&name, cx));
    p.cx.run_until_parked();
    p.cx.simulate_keystrokes("alt-left");
    let stays = cfg!(target_os = "macos");
    assert_eq!(p.inside().is_some(), stays);

    // As on Windows and Linux, wherever this runs.
    (p.cx).update(|_, cx| back_key::bind_to("alt-left", &GoBack, KEY_CONTEXT, cx));
    p.cx.simulate_keystrokes("alt-left");
    assert_eq!(p.inside(), None);
}

#[gpui::test]
fn the_list_is_where_you_left_it_and_the_way_back_stays_in_view(cx: &mut TestAppContext) {
    let mut p = roles(cx, "Host");
    let down: Point<Pixels> = point(px(0.0), px(-120.0));
    let (list, role) = p.view.read_with(p.cx, |p, _| {
        (p.frame.scroll.clone(), p.frame.inner.scroll.clone())
    });
    p.open_the_first();
    let top = p.cx.debug_bounds("role-card-Voice rooms").expect("a card");
    p.go_back();
    list.set_offset(down);
    role.set_offset(down);
    p.open_the_first();
    let card = p.cx.debug_bounds("role-card-Voice rooms");
    assert_eq!(card, Some(top), "a role starts at its top");

    let before = p.cx.debug_bounds("run-back").unwrap();
    role.set_offset(down);
    p.view.update(p.cx, |_, cx| cx.notify());
    p.cx.run_until_parked();
    assert_eq!(role.offset(), down, "it's long enough to scroll");
    assert_eq!(p.cx.debug_bounds("run-back"), Some(before));

    p.go_back();
    assert_eq!(list.offset(), down);
}

#[gpui::test]
fn a_page_that_was_searched_for_shows_itself_not_what_was_open_in_it(cx: &mut TestAppContext) {
    let mut p = roles(cx, "Host");
    p.open_the_first();
    p.view
        .update(p.cx, |p, cx| p.select_tab(RunPage::People, cx));
    p.view.update(p.cx, |p, cx| {
        let (tab, name) = (RunPage::Roles, "Roles");
        p.show_found(Found { tab, name }, cx);
    });
    p.cx.run_until_parked();
    assert_eq!(p.inside(), None);
    assert!(p.cx.update(|_, cx| find::marked("Roles", cx)));
}

#[gpui::test]
fn a_long_name_leaves_room_for_close(cx: &mut TestAppContext) {
    let mut p = roles(cx, "Host");
    let close = p.cx.debug_bounds("run-close").unwrap();
    p.arrive(vec![a_role(&"W".repeat(80), &[])]);
    p.open_the_first();
    assert_eq!(p.cx.debug_bounds("run-close"), Some(close));
}

#[gpui::test]
fn the_keys_arent_lost_with_the_way_back(cx: &mut TestAppContext) {
    let mut p = roles(cx, "Host");
    p.open_the_first();
    let page = p.view.read_with(p.cx, |p, _| p.frame.page.clone());
    // The first stop on the page.
    p.cx.update(|window, cx| window.focus(&page, cx));
    p.cx.simulate_keystrokes("tab");
    assert_eq!(p.has_keys().as_deref(), Some("Back to Roles"));
    // Someone else deletes the role.
    p.arrive(built_ins());
    assert_eq!(p.inside(), None);
    assert!(p.cx.update(|window, _| page.is_focused(window)));
}
