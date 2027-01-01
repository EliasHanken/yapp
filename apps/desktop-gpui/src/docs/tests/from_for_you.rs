//! A page opened from For you: one row at its top, "[‹] For you / Raids / Bosses", and back leads
//! to For you, as you came from there.

use gpui::{Modifiers, MouseButton, NavigationDirection, TestAppContext, px, size};
use yapp_client_core::live_docs::WhyCopied;
use yapp_domain::{DocId, DocKind};

use super::{Fx, RULES, gamers, with_raids};
use crate::a11y_tree;

impl Fx<'_> {
    /// The page at `at` of those the server has, opened by its row in For you.
    fn comes_from_for_you(&mut self, at: usize) {
        let doc = self.kept.lock().unwrap().docs[at][0].summary.clone();
        self.mentioned_in((doc.workspace_id, doc.id), None);
        self.keys("enter");
        assert!(self.shell(|s, _, _| s.docs_open() && !s.activity_open()));
    }

    fn is_in_for_you(&mut self) -> bool {
        self.shell(|s, _, _| s.activity_open() && !s.docs_open())
    }

    fn drawn(&mut self, what: &'static str) -> bool {
        self.o.cx.debug_bounds(what).is_some()
    }

    fn roles(&mut self, role: &str) -> usize {
        a11y_tree::tree(self.o.cx).with_role(role).len()
    }

    fn backs(&mut self) -> Vec<String> {
        let mut named = self.named();
        named.retain(|n| n.starts_with("Button Back to"));
        named
    }
}

#[gpui::test]
fn its_one_row_and_all_ways_back_lead_to_for_you(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.comes_from_for_you(2);
    f.sees("Paragraph", "All of them");
    f.sees("Link", "Raids");
    assert_eq!(f.way(), ["For you", "Raids"]);
    assert!(f.has("Heading", "Bosses"), "{:#?}", f.named());
    assert_eq!(f.backs(), ["Button Back to For you"], "one row");
    assert!(!f.drawn("back-to-activity"));

    let here = f.o.cx.update(|_, cx| crate::keys::BACK.here(cx));
    for keys in ["cmd-[", "escape", &here] {
        f.keys(keys);
        assert!(f.is_in_for_you(), "{keys}");
        f.keys("enter");
        f.sees("Paragraph", "All of them");
    }
    for pressed in ["docs-back", "doc-way-0"] {
        f.click(pressed);
        assert!(f.is_in_for_you(), "{pressed}");
        f.keys("enter");
        f.sees("Paragraph", "All of them");
    }
    let at = f.o.cx.debug_bounds("docs-back").expect("drawn");
    let button = MouseButton::Navigate(NavigationDirection::Back);
    (f.o.cx).simulate_mouse_down(at.center(), button, Modifiers::none());
    f.o.cx.run_until_parked();
    assert!(f.is_in_for_you(), "the mouse's button");
}

/// The tree has the list's rows, and still you never were in the list.
#[gpui::test]
fn with_the_tree_beside_it_back_leads_there_too(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    (f.o.cx).simulate_resize(size(px(1400.0), px(800.0)));
    f.comes_from_for_you(2);
    f.sees("Paragraph", "All of them");
    f.sees("TreeItem", "Bosses. 1 inside");
    assert!(f.drawn("docs-tree"));
    assert_eq!(f.way(), ["For you", "Raids"]);
    assert_eq!(f.backs(), ["Button Back to For you"]);
    f.click("docs-back");
    assert!(f.is_in_for_you());

    // Another page chosen in it.
    f.keys("enter");
    f.sees("TreeItem", "House rules");
    f.click("tree-House rules");
    f.sees("Heading", "Be kind");
    assert_eq!(f.way(), ["For you"]);
    f.keys("cmd-[");
    assert!(f.is_in_for_you(), "by the key too");
}

#[gpui::test]
fn from_a_folder_on_its_path_back_leads_there_too(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.comes_from_for_you(2);
    f.sees("Link", "Raids");
    f.click("doc-way-1");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
    f.sees("TreeItem", "Bosses. Ada, just now, 1 inside");
    assert_eq!(f.way(), ["For you"]);
    assert_eq!(f.backs(), ["Button Back to For you"], "one row");

    // Now you're in Docs: a page opened there leads back to the list.
    f.click("doc-Bosses");
    f.sees("Paragraph", "All of them");
    assert_eq!(f.way(), ["Docs", "Raids"]);
    assert_eq!(f.backs(), ["Button Back to Docs"]);
    f.click("docs-back");
    assert_eq!(f.way(), ["For you"]);
    f.click("docs-back");
    assert!(f.is_in_for_you());

    f.keys("enter");
    f.sees("Link", "Raids");
    f.click("doc-way-1");
    f.keys("cmd-[");
    assert!(f.is_in_for_you(), "by the key too");
}

/// Escape in the list: whatever is open there first, then For you.
#[gpui::test]
fn escape_leads_there_from_the_list_too(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.comes_from_for_you(2);
    f.sees("Link", "Raids");
    f.click("doc-way-1");
    f.sees("TreeItem", "Bosses. Ada, just now, 1 inside");
    assert_eq!(f.way(), ["For you"]);
    let in_list = |f: &mut Fx<'_>, closed: &str| {
        assert!(f.shell(|s, _, _| s.docs_open()), "{closed}");
        assert_eq!(f.way(), ["For you"], "{closed}");
    };

    // Its row's menu, then New's.
    f.keys("home shift-f10");
    assert_eq!(f.roles("Menu"), 1);
    f.keys("escape");
    assert_eq!(f.roles("Menu"), 0);
    in_list(&mut f, "the row's menu");
    f.click("docs-new");
    assert_eq!(f.roles("Menu"), 1);
    f.keys("escape");
    assert_eq!(f.roles("Menu"), 0);
    in_list(&mut f, "New's menu");
    // The field with something in it, and empty.
    f.keys("cmd-f");
    f.types("bos");
    f.sees("Group", "1 page");
    f.keys("escape");
    f.gone("Group", "1 page");
    in_list(&mut f, "what was found");
    f.keys("cmd-f escape");
    in_list(&mut f, "the empty field");
    // A new name being typed.
    f.keys("home f2");
    assert!(f.shell(|s, _, _| s.has_modal()));
    f.keys("escape");
    assert!(!f.shell(|s, _, _| s.has_modal()));
    in_list(&mut f, "the new name");
    f.click("docs-bin");
    f.sees("Heading", "Bin");
    f.keys("escape");
    in_list(&mut f, "the bin");

    f.keys("escape");
    assert!(f.is_in_for_you());
}

/// What waits in the channel under it isn't seen, so it's left as it is.
#[gpui::test]
fn escape_in_the_list_closes_nothing_in_the_channel_under_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.comes_from_for_you(2);
    f.sees("Link", "Raids");
    f.click("doc-way-1");
    f.sees("TreeItem", "Bosses. Ada, just now, 1 inside");
    f.shell(|s, _, cx| s.mark_found(1, cx));
    f.keys("escape");
    assert!(f.is_in_for_you());
    assert!(f.shell(|s, _, _| s.found.is_some()));
}

/// The list you came to by yourself has nothing before it.
#[gpui::test]
fn escape_stays_in_the_list_you_opened_yourself(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.at_docs();
    f.keys("escape");
    assert!(f.shell(|s, _, _| s.docs_open() && !s.activity_open()));
}

#[gpui::test]
fn from_a_page_on_its_path_back_leads_there_too(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.comes_from_for_you(3);
    f.sees("Link", "Bosses");
    assert_eq!(f.way(), ["For you", "Raids", "Bosses"]);
    f.click("doc-way-2");
    f.sees("Paragraph", "All of them");
    assert_eq!(f.way(), ["For you", "Raids"]);
    f.click("docs-back");
    assert!(f.is_in_for_you());
}

#[gpui::test]
fn its_history_leads_back_to_the_page_and_then_to_for_you(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.comes_from_for_you(2);
    f.sees("Paragraph", "All of them");
    f.sees("Link", "Raids");
    f.click("docs-history");
    f.sees("Heading", "History of Bosses");
    assert_eq!(f.way(), ["For you", "Raids", "Bosses"]);
    assert_eq!(f.backs(), ["Button Back to Bosses"], "one row");
    f.click("docs-back");
    f.sees("Paragraph", "All of them");
    assert_eq!(f.way(), ["For you", "Raids"]);
    f.click("docs-history");
    f.sees("Heading", "History of Bosses");
    f.click("doc-way-0");
    assert!(f.is_in_for_you());
}

#[gpui::test]
fn your_copy_of_it_leads_back_to_the_page_and_then_to_for_you(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.pretend_live();
    f.comes_from_for_you(0);
    f.opened(true, 0, RULES);
    f.copied_beside("Mine", WhyCopied::TooLate);
    f.click("doc-copy-see");
    assert!(f.has("Heading", "Your copy of House rules"));
    assert_eq!(f.way(), ["For you", "House rules"]);
    assert_eq!(f.backs(), ["Button Back to House rules"], "one row");
    f.keys("escape");
    assert_eq!(f.written().as_deref(), Some(RULES), "back in the page");
    assert_eq!(f.way(), ["For you"]);
    // From the text you write in.
    f.keys("escape");
    assert!(f.is_in_for_you());
}

#[gpui::test]
fn docs_in_the_sidebar_still_leads_to_the_list(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.comes_from_for_you(2);
    f.sees("Paragraph", "All of them");
    f.click("open-docs");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
    assert_eq!(f.way(), ["For you"], "it still waits");
    f.click("docs-back");
    assert!(f.is_in_for_you());
    // Chosen by yourself, For you isn't where you came from.
    f.shell(|s, window, cx| s.open_docs(window, cx));
    f.sees("TreeItem", "House rules. Ada, just now");
    assert_eq!(f.backs(), [""; 0]);
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    assert_eq!(f.way(), ["Docs"]);
}

/// What you write in has "Cancel" in its header and no way back: For you's row stays over it.
#[gpui::test]
fn while_you_write_for_you_can_still_be_reached(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.comes_from_for_you(2);
    f.sees("Paragraph", "All of them");
    f.click("docs-edit");
    assert_eq!(f.backs(), ["Button Back to For you"], "{:#?}", f.named());
    f.click("back-to-activity");
    assert!(f.is_in_for_you());
    f.keys("enter");
    f.sees("Paragraph", "All of them");
    f.click("docs-edit");
    f.click("doc-leave");
    assert_eq!(f.way(), ["For you", "Raids"]);
    assert!(!f.drawn("back-to-activity"));
}

#[gpui::test]
fn what_you_may_not_see_over_it_isnt_hinted_at(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    let (ws, unseen) = (f.ws, Some(DocId::new()));
    (f.kept.lock().unwrap()).add_in(ws, unseen, DocKind::Page, "Alone", "Just me");
    let at = f.kept.lock().unwrap().docs.len() - 1;
    f.comes_from_for_you(at);
    // Before the list is there as well.
    assert_eq!(f.way(), ["For you"]);
    f.sees("Paragraph", "Just me");
    f.sees("Heading", "Alone");
    assert_eq!(f.way(), ["For you"]);
    (f.o.cx).simulate_resize(size(px(crate::NARROWEST_WINDOW), px(600.0)));
    f.o.cx.run_until_parked();
    assert_eq!(f.way(), ["For you"]);
    assert!(!f.drawn("doc-way-more"));
}

#[gpui::test]
fn in_the_smallest_window_the_list_has_its_way_back_too(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.comes_from_for_you(2);
    f.sees("Link", "Raids");
    f.click("doc-way-1");
    let narrowest = px(crate::NARROWEST_WINDOW);
    (f.o.cx).simulate_resize(size(narrowest, px(600.0)));
    f.o.cx.run_until_parked();
    assert_eq!(f.way(), ["For you"]);
    let (name, find) = ("docs-title", "docs-find-button");
    let [name, find] = [name, find].map(|what| f.o.cx.debug_bounds(what).expect(what));
    assert!(
        name.right() <= find.left() && name.size.width > px(20.0),
        "{name:?}"
    );
    f.click("docs-find-button");
    assert!(!f.has("Heading", "Docs"), "the field has its place");
    let back = f.o.cx.debug_bounds("docs-back").expect("still there");
    assert_eq!(back.size.width, back.size.height);
    f.click("docs-back");
    assert!(f.is_in_for_you());
}
