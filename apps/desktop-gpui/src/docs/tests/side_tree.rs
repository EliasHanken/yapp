//! The pages beside the one that's open: where the tree stands, its keys, and that it follows.

use std::time::Duration;

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use yapp_domain::{DocId, DocKind};

use super::{A_MOMENT, Fx, gamers, with_raids};
use crate::a11y_tree;
use crate::form::testing::{run_jobs, run_jobs_until};

/// The page at the end of a long list.
const LAST: &str = "Page 299";

impl Fx<'_> {
    fn is_wide(&mut self, wide: f32) {
        (self.o.cx).simulate_resize(size(px(wide), px(800.0)));
        self.o.cx.run_until_parked();
    }

    /// The first, open: it's in Bosses, which is in Raids.
    fn reads_in_bosses(&mut self) {
        self.at_docs();
        self.click("doc-Raids");
        self.click("doc-arrow-Bosses");
        self.click("doc-The first");
        self.sees("Paragraph", "It bites");
    }

    fn has_tree(&mut self) -> bool {
        self.o.cx.debug_bounds("docs-tree").is_some()
    }

    /// The names in it, from the top down.
    fn branches(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let rows = tree.with_role("TreeItem").into_iter();
        rows.filter_map(|n| n.label.clone()).collect()
    }

    /// The one that's shown as open, by its name.
    fn marked(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let rows = tree.with_role("TreeItem").into_iter();
        let marked = rows.filter(|n| n.selected == Some(true));
        marked.filter_map(|n| n.label.clone()).collect()
    }

    /// The row in it the keys are on.
    fn keys_at(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let on = tree.active.clone()?;
        let row = tree.nodes.iter().find(|n| n.key == on)?;
        row.label.clone()
    }

    fn keys_to_the_tree(&mut self) {
        for _ in 0..80 {
            self.keys("tab");
            if self.keys_at().is_some() {
                return;
            }
        }
        panic!("Tab never gets into it: {:#?}", self.named());
    }

    /// Longer than others' changes are waited for, and what's asked then is answered.
    fn a_moment_passes(&mut self) {
        run_jobs(&self.o.rt, self.o.cx);
        self.o.cx.executor().advance_clock(A_MOMENT);
        run_jobs(&self.o.rt, self.o.cx);
    }

    /// The server's list changed, by `how`, and it has come.
    fn hears(&mut self, how: impl FnOnce(&mut super::Kept)) {
        let asked = {
            let mut kept = self.kept.lock().unwrap();
            how(&mut kept);
            kept.lists_asked
        };
        self.others_changed_the_list();
        self.did(|kept| kept.lists_asked > asked);
        let page = self.shell(|s, _, _| s.docs_page().cloned().unwrap());
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            cx.update(|_, cx| page.read(cx).has_its_list())
        });
        assert!(came, "the list never came");
    }
}

/// `kept`'s doc that's called `title`.
fn called<'a>(
    kept: &'a mut super::Kept,
    title: &str,
) -> &'a mut yapp_protocol::docs::DocSummaryDto {
    let docs = kept.docs.iter_mut().flatten();
    let mut docs = docs.map(|d| &mut d.summary);
    docs.find(|d| d.title == title).unwrap()
}

#[gpui::test]
fn the_pages_stand_beside_the_open_one_and_open_from_there(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.at_docs();
    assert!(!f.has_tree(), "the list is there itself");
    f.click("doc-Raids");
    f.click("doc-arrow-Bosses");
    f.click("doc-The first");
    f.sees("Paragraph", "It bites");
    assert_eq!(
        f.branches(),
        [
            "House rules",
            "Raids. Folder, 1 inside",
            "Bosses. 1 inside",
            "The first"
        ]
    );
    assert_eq!(f.marked(), ["The first"]);
    let (tree, text) = (
        f.o.cx.debug_bounds("docs-tree").unwrap(),
        f.o.cx.debug_bounds("doc-reading").unwrap(),
    );
    assert_eq!(tree.size.width, px(240.0));
    assert_eq!(tree.right(), text.left());

    f.click("tree-House rules");
    f.sees("Heading", "Be kind");
    assert_eq!(f.marked(), ["House rules"]);
    assert_eq!(f.branches().len(), 4, "the others are as they were");
    // A folder shows what's in it, and nothing else happens.
    f.click("tree-Raids");
    assert_eq!(f.branches(), ["House rules", "Raids. Folder, 1 inside"]);
    assert!(f.has("Heading", "Be kind"));
}

#[gpui::test]
fn the_keys_walk_it_as_they_walk_the_list(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    f.keys_to_the_tree();
    assert_eq!(f.keys_at().as_deref(), Some("The first"));
    f.keys("left");
    assert_eq!(f.keys_at().as_deref(), Some("Bosses. 1 inside"));
    f.keys("left");
    assert_eq!(f.branches().len(), 3, "it's closed");
    assert_eq!(f.marked(), ["Bosses. 1 inside"], "the open page is in it");
    f.keys("right");
    assert_eq!(f.branches().len(), 4);
    f.keys("right");
    assert_eq!(f.keys_at().as_deref(), Some("The first"));
    f.keys("home");
    assert_eq!(f.keys_at().as_deref(), Some("House rules"));
    f.keys("up");
    assert_eq!(f.keys_at().as_deref(), Some("House rules"));
    assert!(f.has("Paragraph", "It bites"), "nothing opens by itself");
    f.keys("end up down down enter");
    assert!(f.has("Paragraph", "It bites"), "it's open already");
    assert_eq!(f.keys_at(), None, "the keys are in the page");
    f.keys_to_the_tree();
    f.keys("home enter");
    f.sees("Heading", "Be kind");
    assert_eq!(f.keys_at(), None);
    // Escape goes to the page first, and from there back to the list.
    f.keys_to_the_tree();
    f.keys("escape");
    assert!(f.has("Heading", "Be kind") && f.keys_at().is_none());
    f.keys("escape");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
}

#[gpui::test]
fn its_one_stop_for_tab_after_the_header_and_its_button_is_first(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    let round = crate::reach_tests::round(f.o.cx);
    let button = round.iter().position(|n| n == "Hide the pages").unwrap();
    let round = [&round[button..], &round[..button]].concat();
    assert_eq!(round[1], "Back to Docs");
    let copy = round.iter().position(|n| n == "Copy as Markdown").unwrap();
    assert!(
        round[copy + 1].starts_with("Pages of Gamers."),
        "{round:#?}"
    );
    assert_eq!(round[copy + 2], "The first", "then the text");
}

#[gpui::test]
fn hidden_it_stays_hidden_and_thats_kept(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    f.click("docs-tree-button");
    assert!(!f.has_tree());
    assert!(f.has("Button", "Show the pages"), "{:#?}", f.named());
    f.keys("escape");
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    assert!(!f.has_tree(), "on another page too");
    let client = f.shell(|s, _, _| s.client.clone());
    let hidden = |f: &mut Fx, is: bool| {
        let kept = run_jobs_until(&f.o.rt, f.o.cx, |_| client.hides_docs_tree() == is);
        assert!(kept, "it's written a moment later");
    };
    hidden(&mut f, true);
    f.click("docs-tree-button");
    assert!(f.has_tree());
    hidden(&mut f, false);
}

#[gpui::test]
fn without_room_it_lies_over_the_page_until_you_chose(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    // The rail and the sidebar are 308 wide, with 8 at the other side, and it takes 240.
    for wide in (900..1400).step_by(20) {
        f.is_wide(wide as f32);
        let text = wide as f32 - 316.0 - 240.0 - 48.0;
        assert_eq!(f.has_tree(), text >= 520.0, "{wide}");
    }
    f.is_wide(1400.0);
    f.click("doc-arrow-Raids");
    f.click("doc-arrow-Raids");
    f.is_wide(1000.0);
    let at = f.o.cx.debug_bounds("doc-reading").unwrap();
    f.click("docs-tree-button");
    assert!(f.has_tree() && f.has("Button", "Hide the pages"));
    assert_eq!(f.o.cx.debug_bounds("doc-reading"), Some(at), "it's over it");
    f.keys("up");
    let on = f.keys_at();
    assert_eq!(on.as_deref(), Some("Bosses. 1 inside"), "from the open one");
    f.keys("escape");
    assert!(!f.has_tree() && f.has("Paragraph", "It bites"));

    // A press beside it does no more than that.
    f.click("docs-tree-button");
    let beside = point(at.right() - px(40.0), at.center().y);
    f.o.cx.simulate_click(beside, Modifiers::none());
    f.o.cx.run_until_parked();
    assert!(!f.has_tree() && f.has("Paragraph", "It bites"));
    // The button takes it away again too, and Tab out of it.
    f.click("docs-tree-button");
    f.click("docs-tree-button");
    assert!(!f.has_tree());
    f.click("docs-tree-button");
    f.keys("tab");
    assert!(!f.has_tree(), "the keys are never under it");

    f.click("docs-tree-button");
    f.click("tree-Raids");
    assert!(f.has_tree(), "a folder only opens or closes");
    f.click("tree-House rules");
    f.sees("Heading", "Be kind");
    assert!(!f.has_tree(), "you chose");
    f.is_wide(1400.0);
    assert!(f.has_tree(), "you never hid it");
}

#[gpui::test]
fn back_leads_back_also_with_it_over_the_page(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    f.is_wide(1000.0);
    f.click("docs-tree-button");
    f.click("docs-back");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    assert!(!f.has_tree());
}

#[gpui::test]
fn it_follows_what_others_do_and_keeps_what_you_closed(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    // Another name, and another place.
    f.hears(|kept| called(kept, "House rules").title = "Rules".into());
    assert_eq!(f.branches()[0], "Rules");
    f.click("doc-arrow-Raids");
    assert_eq!(f.marked(), ["Raids. Folder, 1 inside"]);
    f.hears(|kept| called(kept, "Rules").title = "The rules".into());
    assert_eq!(f.branches().len(), 2, "you closed it: {:#?}", f.branches());

    let ws = f.ws;
    f.hears(|kept| {
        let old = kept.add_in(ws, None, DocKind::Folder, "Old", "");
        called(kept, "The first").parent = Some(old.summary.id);
    });
    assert_eq!(f.marked(), ["The first"], "it's where it went");
    assert!(f.branches().contains(&"Old. Folder, 1 inside".to_owned()));
    // One that goes leaves it.
    f.hears(|kept| (kept.docs).retain(|d| d[0].summary.title != "The first"));
    assert!(!f.branches().iter().any(|row| row == "The first"));
    assert_eq!(f.marked(), [""; 0]);
}

/// Such a page is never sent. If it is after all, nothing says that it's in something.
#[gpui::test]
fn what_you_may_not_see_isnt_hinted_at_in_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    let ws = f.ws;
    let unseen = Some(DocId::new());
    (f.kept.lock().unwrap()).add_in(ws, unseen, DocKind::Page, "Alone", "Just me");
    f.is_wide(1400.0);
    f.at_docs();
    f.click("doc-Alone");
    f.sees("Paragraph", "Just me");
    assert_eq!(f.branches(), ["House rules", "Alone"]);
    let tree = a11y_tree::tree(f.o.cx);
    let rows = tree.with_role("TreeItem");
    assert_eq!(rows[1].nth, Some((2, 2)));
}

#[gpui::test]
fn in_a_long_list_the_open_page_is_in_sight_and_only_a_few_rows_are_drawn(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    let ws = f.ws;
    for n in 0..300 {
        (f.kept.lock().unwrap()).add(ws, &format!("Page {n:03}"), "Words");
    }
    f.is_wide(1400.0);
    f.at_docs();
    // The strip that says there's no connection comes now, and not in between.
    f.o.cx.executor().advance_clock(Duration::from_secs(5));
    f.keys("end enter");
    f.sees("Paragraph", "Words");
    assert_eq!(f.marked(), [LAST]);
    assert!(f.branches().len() < 60, "{}", f.branches().len());
    let is_in_sight = |f: &mut Fx, row: &'static str| {
        let tree = f.o.cx.debug_bounds("docs-tree").unwrap();
        let row = f.o.cx.debug_bounds(row);
        row.is_some_and(|row| row.top() >= tree.top() && row.bottom() <= tree.bottom())
    };
    assert!(is_in_sight(&mut f, "tree-Page 299"));
    // Others make more before it: it stays in sight.
    f.hears(|kept| {
        for n in 0..40 {
            let made = kept.add(ws, &format!("New {n}"), "");
            kept.docs.pop();
            kept.docs.insert(0, vec![made]);
        }
    });
    assert!(is_in_sight(&mut f, "tree-Page 299"));
    f.keys_to_the_tree();
    f.keys("home");
    assert!(is_in_sight(&mut f, "tree-New 39"));
}

#[gpui::test]
fn the_menu_key_is_about_the_row_its_on(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    f.keys_to_the_tree();
    f.keys("home shift-f10");
    assert!(f.has("Menu", "House rules"), "{:#?}", f.named());
    assert_eq!(a11y_tree::tree(f.o.cx).with_role("Menu").len(), 1);
    f.keys("escape");
    assert_eq!(f.keys_at().as_deref(), Some("House rules"));
    f.keys("f2");
    assert!(f.has("Dialog", "Rename the page"), "{:#?}", f.named());
    f.keys("escape");
    let at = f.keys_at();
    assert_eq!(
        at.as_deref(),
        Some("House rules"),
        "back where it was asked"
    );
    // The history of that page, not of the open one.
    f.keys("shift-f10");
    f.click("menu: History");
    f.sees("Heading", "History of House rules");
    assert!(!f.has_tree());
}

/// Where the pointer rests a name that's cut is there in full, but never over the row's menu.
#[gpui::test]
fn a_name_thats_cut_is_told_in_full(cx: &mut TestAppContext) {
    const LONG: &str = "What everyone should have read before the first evening";
    let mut f = gamers(cx, true);
    let ws = f.ws;
    f.kept.lock().unwrap().add(ws, LONG, "Words");
    f.is_wide(1400.0);
    f.at_docs();
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    let tooltip = |f: &mut Fx| {
        f.o.cx.run_until_parked();
        (f.o.cx.executor()).advance_clock(Duration::from_millis(800));
        f.o.cx.update(|window, _| window.refresh());
        f.o.cx.run_until_parked();
        f.o.cx.debug_bounds("tooltip").is_some()
    };
    let at = |f: &mut Fx, row| f.o.cx.debug_bounds(row).unwrap().center();
    let whole = at(&mut f, "tree-House rules");
    f.o.cx.simulate_mouse_move(whole, None, Modifiers::none());
    assert!(!tooltip(&mut f), "it's there already");
    let cut = at(
        &mut f,
        "tree-What everyone should have read before the first evening",
    );
    f.o.cx.simulate_mouse_move(cut, None, Modifiers::none());
    assert!(tooltip(&mut f));
    f.o.cx.simulate_mouse_move(whole, None, Modifiers::none());
    f.o.cx.run_until_parked();
    f.o.cx.simulate_mouse_move(cut, None, Modifiers::none());
    f.o.cx
        .simulate_mouse_down(cut, MouseButton::Right, Modifiers::none());
    f.o.cx
        .simulate_mouse_up(cut, MouseButton::Right, Modifiers::none());
    let beside_it = cut - point(px(1.0), px(0.0));
    f.o.cx
        .simulate_mouse_move(beside_it, None, Modifiers::none());
    assert!(!tooltip(&mut f) && f.has("Menu", LONG), "{:#?}", f.named());
}

#[gpui::test]
fn deleting_the_folder_the_open_page_is_in_leads_to_the_list(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    f.keys_to_the_tree();
    f.keys("home down shift-f10 up enter");
    assert!(f.warns("this folder and the 2 docs in it"));
    f.keys("enter");
    f.sees("Heading", "Docs");
    assert!(!f.has("Paragraph", "It bites"));
}

#[gpui::test]
fn many_changes_close_together_are_asked_for_once(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    run_jobs(&f.o.rt, f.o.cx);
    let asked = f.kept.lock().unwrap().lists_asked;
    let ws = f.ws;
    for n in 0..10 {
        let mut kept = f.kept.lock().unwrap();
        called(&mut kept, "The first").version += 1;
        kept.docs[0][0].summary.title = format!("Rules {n}");
        drop(kept);
        f.shell(|s, _, cx| s.doc_list_changed(ws, cx));
        f.o.cx.executor().advance_clock(Duration::from_millis(90));
        run_jobs(&f.o.rt, f.o.cx);
    }
    f.a_moment_passes();
    assert_eq!(f.kept.lock().unwrap().lists_asked - asked, 1);
    assert_eq!(f.branches()[0], "Rules 9", "the last of them is there");
}

/// Else the answer of a slow server would never be waited for.
#[gpui::test]
fn what_changes_while_the_list_is_on_its_way_is_asked_for_after_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    run_jobs(&f.o.rt, f.o.cx);
    let asked = f.kept.lock().unwrap().lists_asked;
    f.kept.lock().unwrap().slow_lists = Some(Default::default());
    for n in 0..5 {
        f.kept.lock().unwrap().docs[0][0].summary.title = format!("Rules {n}");
        f.others_changed_the_list();
        f.did(|kept| kept.lists_asked > asked);
    }
    f.kept.lock().unwrap().slow_lists = None;
    f.did(|kept| kept.lists_asked == asked + 2);
    f.a_moment_passes();
    assert_eq!(f.kept.lock().unwrap().lists_asked - asked, 2, "once more");
    assert_eq!(f.branches()[0], "Rules 4");
}

/// Others' changes may wait a moment, yours don't.
#[gpui::test]
fn your_own_change_is_asked_for_at_once(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.is_wide(1400.0);
    f.reads_in_bosses();
    run_jobs(&f.o.rt, f.o.cx);
    let asked = f.kept.lock().unwrap().lists_asked;
    let ws = f.ws;
    f.shell(|s, _, cx| s.doc_list_changed(ws, cx));
    f.keys_to_the_tree();
    f.keys("home f2 cmd-a");
    f.types("The rules");
    f.keys("enter");
    // The clock stands still.
    run_jobs(&f.o.rt, f.o.cx);
    assert_eq!(f.branches()[0], "The rules");
    assert_eq!(f.kept.lock().unwrap().lists_asked - asked, 1);
    f.a_moment_passes();
    let asked = f.kept.lock().unwrap().lists_asked - asked;
    assert_eq!(asked, 1, "what others changed was in it");
}

/// Not once more for each row in sight: the list may be long, and it's drawn while you type.
#[gpui::test]
fn a_draw_doesnt_go_through_the_list_for_each_row(cx: &mut TestAppContext) {
    const PAGES: usize = 400;
    let mut f = gamers(cx, true);
    f.pretend_live();
    let ws = f.ws;
    for n in 1..PAGES {
        (f.kept.lock().unwrap()).add(ws, &format!("Page {n:03}"), "Words");
    }
    f.is_wide(1400.0);
    f.at_docs();
    let list = f.steps() / PAGES;
    assert!(list <= 3, "{list} times for the list");
    f.keys("home enter");
    f.opened(true, 0, super::RULES);
    assert_eq!(f.written().as_deref(), Some(super::RULES));
    assert!(f.has_tree());
    // The page's own text takes a few steps too.
    assert_eq!(f.steps() / PAGES, 1, "the tree beside a page");
}

#[gpui::test]
fn the_tree_and_the_page_each_say_theyre_loading(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.is_wide(1400.0);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.slow_lists = Some(Default::default());
        kept.slow_pages = Some(Default::default());
    }
    let doc = f.kept.lock().unwrap().docs[0][0].summary.clone();
    f.mentioned_in((doc.workspace_id, doc.id), None);
    f.keys("enter");
    f.o.cx.executor().advance_clock(Duration::from_millis(151));
    f.o.cx.run_until_parked();
    assert!(f.has_tree());
    let tree = a11y_tree::tree(f.o.cx);
    let says = tree.with_role("Status").into_iter();
    let says: Vec<_> = says
        .filter(|n| n.label.as_deref() == Some("Loading…"))
        .map(|n| &n.key)
        .collect();
    assert_eq!(says.len(), 2, "{:#?}", f.named());
    assert_ne!(says[0], says[1]);
}
