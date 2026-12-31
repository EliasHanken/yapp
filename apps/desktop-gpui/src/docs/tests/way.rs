//! The path over what's open: where it is, and back as a button beside it.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext, point, px, size};
use yapp_domain::{DocId, DocKind};

use super::{Fx, gamers, with_raids};
use crate::a11y_tree;

const LONG: &str = "What everyone should have read before the first evening";
const LONG_TOO: &str = "What everyone may read after the first evening is over";

impl Fx<'_> {
    /// What stands before the last name, as a screen reader is told it.
    pub(super) fn way(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let before = tree.children_of(tree.labelled("Where this is"));
        before.into_iter().filter_map(|n| n.label.clone()).collect()
    }

    fn has_keys(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    }

    /// The first, open from the tree: it's in Bosses, which is in Raids.
    fn reads_the_first(&mut self) {
        self.at_docs();
        self.click("doc-Raids");
        self.click("doc-arrow-Bosses");
        assert_eq!(
            self.rows().len(),
            4,
            "the arrow shows what's inside, and opens nothing"
        );
        self.click("doc-The first");
        self.sees("Paragraph", "It bites");
    }

    fn drawn_dots(&mut self) -> bool {
        self.o.cx.debug_bounds("doc-way-more").is_some()
    }

    fn times(&mut self, words: &str) -> usize {
        let named = self.named();
        named.iter().filter(|n| n.contains(words)).count()
    }
}

#[gpui::test]
fn the_way_to_a_page_is_over_it_once_and_leads_back(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.reads_the_first();
    assert_eq!(f.way(), ["Docs", "Raids", "Bosses"]);
    assert_eq!(f.times("Link Raids"), 1, "{:#?}", f.named());
    assert!(f.has("Heading", "The first") && f.has("Button", "Back to Docs"));
    f.click("doc-way-2");
    f.sees("Paragraph", "All of them");
    f.click("doc-way-1");
    assert_eq!(f.rows().len(), 4, "a folder is shown in the list, open");
    f.click("doc-The first");
    f.sees("Paragraph", "It bites");
    f.click("doc-way-0");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
}

#[gpui::test]
fn the_keys_go_from_back_through_the_names_to_the_rest(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.reads_the_first();
    let round = crate::reach_tests::round(f.o.cx);
    let back = round.iter().position(|n| n == "Back to Docs").unwrap();
    let round = [&round[back..], &round[..back]].concat();
    assert_eq!(
        round[..5],
        [
            "Back to Docs",
            "Docs",
            "Raids",
            "Bosses",
            "Copy as Markdown"
        ]
    );
    for _ in 0..80 {
        if f.has_keys().as_deref() == Some("Bosses") {
            break;
        }
        f.keys("tab");
    }
    crate::reach_tests::press(f.o.cx, "enter");
    f.sees("Paragraph", "All of them");
}

#[gpui::test]
fn in_a_small_window_the_middle_is_in_a_menu_and_nothing_else_gives_way(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    let bosses = f.kept.lock().unwrap().docs[2][0].summary.id;
    let ws = f.ws;
    (f.kept.lock().unwrap()).add_in(ws, Some(bosses), DocKind::Page, LONG, "Read it");
    f.at_docs();
    f.click("doc-Raids");
    f.click("doc-arrow-Bosses");
    f.click(format!("doc-{LONG}").leak());
    f.sees("Paragraph", "Read it");
    (f.o.cx).simulate_resize(size(px(1600.0), px(600.0)));
    f.o.cx.run_until_parked();
    assert_eq!(f.way(), ["Docs", "Raids", "Bosses"]);
    let square = f.o.cx.debug_bounds("docs-back").unwrap().size;
    for wide in (560..=1600).rev().step_by(40) {
        (f.o.cx).simulate_resize(size(px(wide as f32), px(600.0)));
        f.o.cx.run_until_parked();
        for button in [
            "docs-back",
            "docs-copy",
            "docs-history",
            "docs-edit",
            "docs-delete",
        ] {
            let at = f.o.cx.debug_bounds(button).expect(button);
            assert_eq!(at.size, square, "{button}, {wide}");
            assert!(at.right() <= px(wide as f32), "{button}, {wide}: {at:?}");
        }
        assert!(f.has("Heading", LONG), "{wide}");
    }
    let dots = f.o.cx.debug_bounds("doc-way-more").expect("not all fit");
    let behind = f.way().into_iter().find(|n| n.contains(" / ")).unwrap();
    assert!(behind.ends_with("Raids / Bosses"), "{behind}");
    let tooltip = |f: &mut Fx| {
        f.o.cx.run_until_parked();
        f.o.cx.executor().advance_clock(Duration::from_millis(800));
        f.o.cx.update(|window, _| window.refresh());
        f.o.cx.run_until_parked();
        f.o.cx.debug_bounds("tooltip")
    };
    (f.o.cx).simulate_mouse_move(dots.center(), None, Modifiers::none());
    assert!(tooltip(&mut f).is_some(), "it says what's behind it");
    f.o.cx.simulate_click(dots.center(), Modifiers::none());
    f.o.cx.run_until_parked();
    assert!(f.has("MenuItem", "Raids"), "{:#?}", f.named());
    let on_it = dots.center() + point(px(1.0), px(0.0));
    f.o.cx.simulate_mouse_move(on_it, None, Modifiers::none());
    assert!(tooltip(&mut f).is_none(), "the menu says it now");
    f.click("menu: Bosses");
    f.sees("Paragraph", "All of them");
}

#[gpui::test]
fn the_menu_goes_once_theres_room_for_all_names(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    let raids = f.kept.lock().unwrap().docs[1][0].summary.id;
    let ws = f.ws;
    (f.kept.lock().unwrap()).add_in(ws, Some(raids), DocKind::Page, LONG, "Read it");
    f.at_docs();
    f.click("doc-Raids");
    f.click(format!("doc-{LONG}").leak());
    f.sees("Paragraph", "Read it");
    (f.o.cx).simulate_resize(size(px(crate::NARROWEST_WINDOW), px(600.0)));
    f.o.cx.run_until_parked();
    f.click("doc-way-more");
    assert!(f.has("MenuItem", "Raids"), "{:#?}", f.named());
    (f.o.cx).simulate_resize(size(px(1600.0), px(600.0)));
    f.o.cx.run_until_parked();
    assert!(!f.has("MenuItem", "Raids"), "{:#?}", f.named());
    f.keys("escape");
    assert!(
        f.has("Heading", "Docs"),
        "the keys are lost: {:#?}",
        f.named()
    );
}

/// What the page is in is behind "…", in the smallest window, with another page beside it.
fn deep_in_a_small_window(cx: &mut TestAppContext) -> Fx<'_> {
    let mut f = with_raids(cx, true);
    let bosses = f.kept.lock().unwrap().docs[2][0].summary.id;
    let ws = f.ws;
    for (title, text) in [(LONG, "Read it"), (LONG_TOO, "Read on")] {
        (f.kept.lock().unwrap()).add_in(ws, Some(bosses), DocKind::Page, title, text);
    }
    f.at_docs();
    f.click("doc-Raids");
    f.click("doc-arrow-Bosses");
    f.click(format!("doc-{LONG}").leak());
    f.sees("Paragraph", "Read it");
    (f.o.cx).simulate_resize(size(px(crate::NARROWEST_WINDOW), px(600.0)));
    f.o.cx.run_until_parked();
    f
}

#[gpui::test]
fn whether_the_menu_of_the_path_is_open_is_told(cx: &mut TestAppContext) {
    let mut f = deep_in_a_small_window(cx);
    let is_open = |f: &mut Fx| {
        let tree = a11y_tree::tree(f.o.cx);
        let label = |n: &&a11y_tree::A11yNode| n.label.clone().unwrap_or_default();
        let mut dots = (tree.nodes.iter()).filter(|n| label(n).starts_with("More of the path"));
        dots.next().expect("not all fit").expanded
    };
    assert_eq!(is_open(&mut f), Some(false));
    f.click("doc-way-more");
    assert_eq!(is_open(&mut f), Some(true));
    f.keys("escape");
    assert_eq!(is_open(&mut f), Some(false));
}

#[gpui::test]
fn the_menu_goes_with_its_page_when_thats_deleted(cx: &mut TestAppContext) {
    let mut f = deep_in_a_small_window(cx);
    let all = f.texts().len();
    f.click("docs-delete");
    f.slow();
    f.keys("enter");
    f.did(|kept| kept.docs.len() < all);
    f.click("doc-way-more");
    assert!(f.has("MenuItem", "Raids"), "{:#?}", f.named());
    f.answers();
    f.sees("Heading", "Docs");
    f.click(format!("doc-{LONG_TOO}").leak());
    f.sees("Paragraph", "Read on");
    assert!(f.drawn_dots(), "the names are behind it here too");
    assert!(!f.has("MenuItem", "Raids"), "{:#?}", f.named());
}

/// Such a page is never sent, as whoever can't see the one can't see the other. If it is after all,
/// nothing says that there's more.
#[gpui::test]
fn what_you_may_not_see_isnt_hinted_at(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    let ws = f.ws;
    let unseen = Some(DocId::new());
    (f.kept.lock().unwrap()).add_in(ws, unseen, DocKind::Page, "Alone", "Just me");
    f.at_docs();
    f.click("doc-Alone");
    f.sees("Paragraph", "Just me");
    assert_eq!(f.way(), ["Docs"]);
    (f.o.cx).simulate_resize(size(px(crate::NARROWEST_WINDOW), px(600.0)));
    f.o.cx.run_until_parked();
    assert!(f.o.cx.debug_bounds("doc-way-more").is_none());
}

#[gpui::test]
fn a_name_that_went_out_of_your_sight_leaves_the_path(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.reads_the_first();
    let mut kept = f.kept.lock().unwrap();
    kept.docs.retain(|versions| {
        let title = &versions[0].summary.title;
        title != "Raids" && title != "Bosses"
    });
    drop(kept);
    let ws = f.ws;
    f.shell(|s, _, cx| s.doc_list_changed(ws, cx));
    f.gone("Link", "Raids");
    assert_eq!(f.way(), ["Docs"]);
}

#[gpui::test]
fn from_the_history_the_pages_name_leads_back_to_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("doc-Raids");
    f.click("doc-Bosses");
    f.sees("Paragraph", "All of them");
    f.click("docs-history");
    f.sees("Heading", "History of Bosses");
    assert_eq!(f.way(), ["Docs", "Raids", "Bosses"]);
    assert!(f.has("Button", "Back to Bosses"));
    f.click("doc-way-2");
    f.sees("Paragraph", "All of them");
    assert!(!f.has("Heading", "History of Bosses"));
    f.click("docs-history");
    f.sees("Heading", "History of Bosses");
    f.click("doc-way-0");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
}
