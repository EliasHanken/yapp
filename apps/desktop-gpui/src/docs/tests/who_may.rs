//! What the list of pages offers goes by what you may do there: as a member who writes, as one who
//! only reads, as someone who manages the workspace, and on a server from before members wrote.

use gpui::TestAppContext;
use yapp_domain::DocKind;

use super::{Fx, gamers, with_raids};
use crate::a11y_tree;

const INSIDE: [&str; 2] = ["New page inside", "New folder inside"];

impl Fx<'_> {
    /// What's in the menu of the row called `title`.
    fn menu_of(&mut self, title: &str) -> Vec<String> {
        self.click(format!("doc-more-{title}").leak());
        assert!(self.has("Menu", title), "{:#?}", self.named());
        let items = a11y_tree::tree(self.o.cx).nodes.into_iter();
        let items = items.filter(|n| n.role == "MenuItem");
        let items = items.filter_map(|n| n.label).collect();
        self.keys("escape");
        items
    }

    /// Where `title` can be moved to, from its menu.
    fn places_for(&mut self, title: &str) -> Vec<String> {
        self.click(format!("doc-more-{title}").leak());
        self.click("menu: Move…");
        let tree = a11y_tree::tree(self.o.cx);
        let places = tree.children_of(tree.labelled("Where it can go"));
        let places = places.into_iter().filter(|n| n.role == "ListItem");
        let places = places.filter_map(|n| n.label.clone()).collect();
        self.keys("escape");
        places
    }

    /// With no page anywhere, what's said in place of the list.
    fn says_of_nothing(&mut self) -> Vec<String> {
        self.kept.lock().unwrap().docs.clear();
        self.click("open-docs");
        self.sees("Heading", "Nothing written yet");
        let notes = a11y_tree::tree(self.o.cx).nodes.into_iter();
        let notes = notes.filter(|n| n.role == "Note");
        notes.filter_map(|n| n.label).collect()
    }
}

/// Besides Ada's House rules and Raids there's your own page, and Officers, a folder you may only
/// read, with a page in it that you may change.
fn as_a_member(cx: &mut TestAppContext) -> Fx<'_> {
    let f = with_raids(cx, true);
    let mut kept = f.kept.lock().unwrap();
    kept.only_writes = true;
    kept.add_in(f.ws, None, DocKind::Page, "My notes", "");
    let officers = kept.add_in(f.ws, None, DocKind::Folder, "Officers", "");
    let officers = Some(officers.summary.id);
    kept.add_in(f.ws, officers, DocKind::Page, "Loot", "");
    for versions in &mut kept.docs {
        let doc = &mut versions[0].summary;
        doc.may_change = Some(doc.title != "Officers");
        doc.may_delete = Some(doc.title == "My notes");
    }
    drop(kept);
    f
}

fn in_one<'a>(parts: &[&[&'a str]]) -> Vec<&'a str> {
    parts.concat()
}

#[gpui::test]
fn a_member_writes_everywhere_and_deletes_only_their_own(cx: &mut TestAppContext) {
    let mut f = as_a_member(cx);
    f.at_docs();
    assert!(f.has("Button", "New in Gamers"));
    let page = in_one(&[&["Open"], &INSIDE, &["Rename", "History", "Move…"]]);
    assert_eq!(f.menu_of("House rules"), page);
    let folder = in_one(&[&["Open"], &INSIDE, &["Rename", "Move…"]]);
    assert_eq!(f.menu_of("Raids"), folder);
    assert_eq!(f.menu_of("My notes"), in_one(&[&page, &["Delete"]]));
    // In Latest a row offers the same.
    f.click("docs-latest");
    assert_eq!(f.menu_of("House rules"), page);
}

#[gpui::test]
fn in_a_folder_thats_only_to_read_a_member_changes_no_place(cx: &mut TestAppContext) {
    let mut f = as_a_member(cx);
    f.at_docs();
    assert!(!f.has("Button", "Menu for Officers"));
    // It's the last.
    f.keys("end shift-f10 f2");
    let tree = a11y_tree::tree(f.o.cx);
    assert!(tree.with_role("Menu").is_empty() && tree.with_role("Dialog").is_empty());
    f.keys("right");
    f.sees("TreeItem", "Loot. Ada, just now");
    let theirs = in_one(&[&["Open"], &INSIDE, &["Rename", "History"]]);
    assert_eq!(f.menu_of("Loot"), theirs, "it stays where it is");
    let places = f.places_for("House rules");
    assert!(!places.iter().any(|p| p == "Officers"), "{places:#?}");
    assert!(places.iter().any(|p| p == "Raids"), "{places:#?}");
    // Something new goes to the top, as it can't go in there.
    f.keys("cmd-n");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
}

#[gpui::test]
fn who_only_reads_is_offered_nothing_to_change(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    for versions in &mut f.kept.lock().unwrap().docs {
        let doc = &mut versions[0].summary;
        (doc.may_change, doc.may_delete) = (Some(false), Some(false));
    }
    f.at_docs();
    let offered = |f: &mut Fx| {
        let named = f.named();
        let offers =
            |n: &String| n.starts_with("Button New in") || n.starts_with("Button Menu for");
        named.into_iter().filter(offers).collect::<Vec<_>>()
    };
    assert_eq!(offered(&mut f), [""; 0]);
    f.click("docs-latest");
    assert_eq!(offered(&mut f), [""; 0]);
    f.keys("shift-f10 f2 cmd-n");
    let tree = a11y_tree::tree(f.o.cx);
    assert!(tree.with_role("Menu").is_empty() && tree.with_role("Dialog").is_empty());
    f.is_told("You can’t make pages in Gamers.");
}

#[gpui::test]
fn who_manages_the_workspace_does_all_of_it(cx: &mut TestAppContext) {
    let mut f = as_a_member(cx);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.only_writes = false;
        for versions in &mut kept.docs {
            let doc = &mut versions[0].summary;
            (doc.may_change, doc.may_delete) = (Some(true), Some(true));
            doc.closed = doc.title == "Officers";
        }
    }
    f.at_docs();
    let ends = ["Move…", "Who can see and change it…", "Delete"];
    let page = in_one(&[&["Open"], &INSIDE, &["Rename", "History"], &ends]);
    assert_eq!(f.menu_of("House rules"), page);
    let folder = in_one(&[&["Open"], &INSIDE, &["Rename"], &ends]);
    assert_eq!(f.menu_of("Officers"), folder);
    // Also what hides it.
    let places = f.places_for("House rules");
    assert!(places.iter().any(|p| p == "Officers"), "{places:#?}");
}

#[gpui::test]
fn an_older_server_goes_on_as_it_did(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.is_older = true;
        kept.docs[1][0].summary.closed = true;
    }
    f.at_docs();
    let ends = ["Move…", "Who can see and change it…", "Delete"];
    let page = in_one(&[&["Open"], &INSIDE, &["Rename", "History"], &ends]);
    assert_eq!(f.menu_of("House rules"), page);
    let places = f.places_for("House rules");
    assert!(places.iter().any(|p| p == "Raids"), "{places:#?}");
}

#[gpui::test]
fn nothing_new_goes_in_what_stands_as_deep_as_it_can(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let mut over = None;
    for level in 1..=yapp_domain::MAX_DOC_DEPTH {
        let mut kept = f.kept.lock().unwrap();
        let folder = kept.add_in(f.ws, over, DocKind::Folder, &format!("Level {level}"), "");
        over = Some(folder.summary.id);
    }
    f.at_docs();
    f.keys("down right right right right right right right right right right");
    assert_eq!(f.menu_of("Level 5")[1..3], INSIDE);
    let last = f.menu_of("Level 6");
    assert!(
        !last.iter().any(|item| INSIDE.contains(&&item[..])),
        "{last:#?}"
    );
}

#[gpui::test]
fn with_no_pages_a_member_is_told_that_everyone_writes(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.kept.lock().unwrap().only_writes = true;
    let says =
        "Pages stay when the chat has moved on. Everyone in Gamers can read and change them.";
    assert_eq!(f.says_of_nothing(), [says]);
}

#[gpui::test]
fn with_no_pages_who_manages_is_told_they_may_say_otherwise(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let says = "Pages stay when the chat has moved on. Everyone in Gamers can read and change them, \
                unless you say otherwise.";
    assert_eq!(f.says_of_nothing(), [says]);
}

#[gpui::test]
fn with_no_pages_on_an_older_server_everyone_only_reads(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.kept.lock().unwrap().is_older = true;
    let says = "Pages stay when the chat has moved on. Everyone in Gamers can read them, unless you \
                say otherwise.";
    assert_eq!(f.says_of_nothing(), [says]);
}
