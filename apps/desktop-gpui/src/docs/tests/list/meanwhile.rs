//! The list of pages where something else is going on: a menu that's open, a list that's away or
//! still to come, a row out of sight.

use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, point, px, size};
use time::Duration;

use super::super::{Fx, RULES, gamers, with_raids};
use crate::a11y_tree;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::person;

/// House rules is only for Raiders, and the list says so.
fn only_for_raiders(cx: &mut TestAppContext) -> Fx<'_> {
    let mut f = with_raids(cx, true);
    f.shell(|s, _, _| {
        let ws = s.workspaces[1].id;
        let me = yapp_domain::Standing::built_in(yapp_domain::Role::Owner);
        s.client.pretend_all_to_run(ws, me)
    });
    f.at_docs();
    f.keys("shift-f10 up up enter");
    f.sees("RadioButton", "Everyone in the workspace");
    f.click("doc-access-see-some");
    f.click("doc-access-see-Raiders");
    f.click("doc-access-save");
    f.sees("TreeItem", "House rules. Ada, just now, only for Raiders");
    f.keys("escape");
    f
}

impl Fx<'_> {
    /// Someone else has it be for two people, and nobody says so here.
    fn is_for_two_instead(&mut self) {
        let mut kept = self.kept.lock().unwrap();
        let set = kept.access.as_mut().expect("it was set");
        set.roles.clear();
        set.people = vec![person("Tom").id, person("Mo").id];
    }

    /// Which of how many each with `role` says it is, from the top down.
    fn places(&mut self, role: &str) -> Vec<(u64, u64)> {
        let tree = a11y_tree::tree(self.o.cx);
        let mut all: Vec<_> = tree.with_role(role).iter().filter_map(|n| n.nth).collect();
        all.sort();
        all
    }
}

#[gpui::test]
fn a_new_place_is_forgotten_with_its_menu(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down");
    f.click("docs-new");
    f.click("menu: Somewhere else");
    f.click("menu: Gamers");
    assert!(f.has("Label", "In Gamers"));
    f.o.cx
        .simulate_click(point(px(700.0), px(650.0)), Modifiers::none());
    f.o.cx.run_until_parked();
    assert!(!f.has("MenuItem", "Page"), "closed");
    f.keys("home down");
    assert!(f.has("Button", "New in Raids"), "{:#?}", f.named());
}

#[gpui::test]
fn cmd_n_in_the_menu_of_new_closes_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-new");
    f.keys("cmd-n");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    f.keys("escape");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
    assert!(!f.has("MenuItem", "Page"), "still open: {:#?}", f.named());
}

#[gpui::test]
fn f2_in_a_rows_menu_closes_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("shift-f10");
    f.keys("f2");
    assert!(f.has("Dialog", "Rename the page"), "{:#?}", f.named());
    assert!(!f.has("MenuItem", "Rename"), "still open: {:#?}", f.named());
}

#[gpui::test]
fn names_changed_while_docs_was_away_arent_old(cx: &mut TestAppContext) {
    let mut f = only_for_raiders(cx);
    f.shell(|s, _, cx| s.close_docs(cx));
    f.is_for_two_instead();
    let asked = f.kept.lock().unwrap().lists_asked;
    let ws = f.ws;
    f.shell(|s, _, cx| s.doc_list_changed(ws, cx));
    f.shell(|s, window, cx| s.open_docs(window, cx));
    f.did(|kept| kept.lists_asked > asked);
    f.sees("TreeItem", "House rules. Ada, just now, only for 2 people");
}

#[gpui::test]
fn a_folder_over_a_page_opened_from_latest_is_shown(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-latest");
    f.click("doc-Bosses");
    let came = run_jobs_until(&f.o.rt, f.o.cx, |cx| cx.debug_bounds("doc-way-1").is_some());
    assert!(came, "{:#?}", f.named());
    f.click("doc-way-1");
    assert!(
        f.named().iter().any(|n| n.contains("Raids. Folder")),
        "{:#?}",
        f.named()
    );
}

#[gpui::test]
fn a_folder_made_in_latest_is_seen(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-latest");
    f.makes("Folder");
    f.types("Loot");
    f.keys("enter");
    f.sees("TreeItem", "Loot. Folder, Empty");
}

#[gpui::test]
fn the_menu_key_works_with_its_row_out_of_sight(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let ws = f.ws;
    for n in 0..200 {
        f.kept.lock().unwrap().add(ws, &format!("Page {n}"), RULES);
    }
    f.o.cx.simulate_resize(size(px(1200.0), px(600.0)));
    f.at_docs();
    f.o.cx.simulate_event(ScrollEvent {
        position: point(px(900.0), px(550.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-3000.0))),
        ..ScrollEvent::default()
    });
    f.o.cx.run_until_parked();
    f.keys("shift-f10");
    assert!(f.has("MenuItem", "Rename"), "nothing came");
}

#[gpui::test]
fn open_on_an_open_folder_keeps_it_open(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("doc-Raids");
    assert!(f.o.cx.debug_bounds("doc-Bosses").is_some());
    f.keys("shift-f10");
    f.click("menu: Open");
    assert!(f.o.cx.debug_bounds("doc-Bosses").is_some(), "it closed");
}

#[gpui::test]
fn latest_says_so_when_there_are_only_folders(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.kept.lock().unwrap().docs.clear();
    f.click("open-docs");
    f.sees("Heading", "Nothing written yet");
    f.click("docs-new");
    f.click("menu: Folder");
    f.types("Loot");
    f.keys("enter");
    f.sees("TreeItem", "Loot. Folder, Empty");
    f.click("docs-latest");
    assert!(
        f.has("Status", "No pages yet, only folders."),
        "{:#?}",
        f.named()
    );
}

#[gpui::test]
fn names_changed_while_a_page_was_read_arent_old(cx: &mut TestAppContext) {
    let mut f = only_for_raiders(cx);
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    f.is_for_two_instead();
    f.keys("escape");
    f.sees("TreeItem", "House rules. Ada, just now, only for 2 people");
}

#[gpui::test]
fn names_changed_while_the_connection_was_away_arent_old(cx: &mut TestAppContext) {
    let mut f = only_for_raiders(cx);
    f.is_for_two_instead();
    f.shell(|s, _, cx| s.connection_renewed(cx));
    f.sees("TreeItem", "House rules. Ada, just now, only for 2 people");
}

#[gpui::test]
fn who_may_not_set_it_any_more_has_no_names(cx: &mut TestAppContext) {
    let mut f = only_for_raiders(cx);
    f.kept.lock().unwrap().may_write = false;
    f.hears_of_it();
    f.sees("TreeItem", "House rules. Ada, just now, only some see it");
}

#[gpui::test]
fn a_place_chosen_in_new_goes_for_its_keys_too(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-new");
    f.click("menu: Somewhere else");
    f.click("menu: Raids");
    f.keys("cmd-n");
    assert!(f.has("Heading", "New page in Raids"), "{:#?}", f.named());
}

#[gpui::test]
fn find_closes_the_menu_thats_open(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("shift-f10 cmd-f");
    assert!(!f.has("MenuItem", "Rename"), "{:#?}", f.named());
    f.types("bos");
    assert_eq!(f.under("1 page").len(), 1);
}

#[gpui::test]
fn nothing_is_missing_by_that_name_until_every_list_has_come(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.kept.lock().unwrap().slow_lists = Some(Default::default());
    f.click("open-docs");
    f.keys("cmd-f");
    f.types("bos");
    assert!(!f.has("Status", "No page is called “bos”."));
    assert!(f.has("Group", "Gamers"), "{:#?}", f.named());
    f.kept.lock().unwrap().slow_lists = None;
    f.sees("Group", "1 page");
}

#[gpui::test]
fn each_page_says_which_it_is_of_how_many(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-latest");
    assert_eq!(f.places("ListItem"), [(1, 3), (2, 3), (3, 3)]);
    f.keys("cmd-f");
    f.types("r");
    assert_eq!(f.places("ListBoxOption"), [(1, 3), (2, 3), (3, 3)]);
    let chosen = |f: &mut Fx| {
        let tree = a11y_tree::tree(f.o.cx);
        let mut options = tree.with_role("ListBoxOption").into_iter();
        options
            .find(|n| n.selected == Some(true))
            .and_then(|n| n.nth)
    };
    assert_eq!(chosen(&mut f), Some((1, 3)));
    f.keys("down");
    assert_eq!(chosen(&mut f), Some((2, 3)));
}

#[gpui::test]
fn the_keys_make_nothing_in_another_workspace_unasked(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    let work = f.shell(|s, _, _| s.workspaces[0].id);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.add(work, "Handbook", RULES);
        kept.only_read = Some(work);
    }
    f.at_docs();
    f.keys("home cmd-n");
    f.is_told("You can’t make pages in Work.");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
    f.keys("cmd-shift-n");
    f.is_told("You can’t make folders in Work.");
    assert!(a11y_tree::tree(f.o.cx).with_role("Dialog").is_empty());
}

#[gpui::test]
fn whats_typed_in_find_is_gone_after_new_and_after_leaving(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("cmd-f");
    f.types("bos");
    f.keys("cmd-n");
    assert!(f.has("Heading", "New page in Raids"), "{:#?}", f.named());
    f.keys("escape");
    assert!(f.has("Group", "Gamers"), "{:#?}", f.named());
    f.keys("cmd-f");
    f.types("bos");
    assert!(!f.has("Group", "Gamers"));
    f.shell(|s, _, cx| s.close_docs(cx));
    f.shell(|s, window, cx| s.open_docs(window, cx));
    assert!(f.has("Group", "Gamers"), "{:#?}", f.named());
}

#[gpui::test]
fn a_list_that_failed_as_you_left_a_page_reads_nothing_later(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.kept.lock().unwrap().broken = true;
    f.keys("escape");
    f.is_told("This list may be old.");
    f.kept.lock().unwrap().broken = false;
    f.changed("House rules", "Tom", Duration::ZERO);
    f.hears_of_it();
    f.sees("TreeItem", "House rules. Tom, just now");
    assert!(f.is_new("House rules"));
}

#[gpui::test]
fn the_menu_key_in_latest_has_the_pages_own_menu(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-latest");
    f.keys("home");
    f.keys("shift-f10");
    assert!(f.has("MenuItem", "Rename"), "{:#?}", f.named());
    assert!(!f.has("MenuItem", "View profile"), "{:#?}", f.named());
    f.keys("escape");
    assert!(!f.has("MenuItem", "Rename"), "{:#?}", f.named());
}
