//! Whoever has a picture or a name in Docs: a click shows their card, and the right button the
//! menu they have everywhere.

use gpui::TestAppContext;
use yapp_protocol::http::UserDto;

use super::super::{Fx, RULES};
use super::comments::{about_kind, with_comments};
use super::{at_rules_live, cursor, is_there};
use crate::shell_fixture::person;

impl Fx<'_> {
    /// The menu that's open is a person's, and the page's own isn't there.
    fn offers_what_a_person_has(&mut self) {
        for what in ["Message", "View profile", "Copy username", "Block"] {
            assert!(self.offers(what), "no {what}: {:#?}", self.offered());
        }
        for what in ["Paste", "Select all", "Rename", "Keep out of #plans…"] {
            assert!(!self.offers(what), "{what}: {:#?}", self.offered());
        }
    }

    /// The right button on `what` opens the menu of `name`, whose card is a step from there.
    fn has_the_menu_of(&mut self, what: &'static str, name: &str) {
        self.right_on(what);
        self.offers_what_a_person_has();
        assert!(!self.offers("Text…"), "there's no text");
        self.choose("View profile");
        self.has_the_card_of(name);
    }

    fn has_the_card_of(&mut self, name: &str) {
        self.sees("Dialog", &format!("Profile of {name}"));
        self.keys("escape");
        self.gone("Dialog", &format!("Profile of {name}"));
    }
}

/// Mira is in House rules and writes at its end; Jonas reads it.
fn with_two(cx: &mut TestAppContext) -> (Fx<'_>, UserDto) {
    let mut f = at_rules_live(cx, true);
    let (mira, jonas) = (person("Mira"), person("Jonas"));
    f.knows(&[&mira, &jonas]);
    f.are_there(vec![is_there(&mira, true), is_there(&jonas, false)]);
    f.cursors(0, vec![cursor(7, &mira, 3, 3)]);
    (f, mira)
}

#[gpui::test]
fn who_is_in_the_page_has_a_card_and_a_menu(cx: &mut TestAppContext) {
    let (mut f, _) = with_two(cx);
    for (face, name) in [
        ("doc-person: Mira, writing", "Mira"),
        ("doc-person: Jonas, reading", "Jonas"),
    ] {
        f.click(face);
        f.has_the_card_of(name);
        f.has_the_menu_of(face, name);
    }
    assert!(f.has("Button", "Jonas, reading"), "the keys get there too");
}

#[gpui::test]
fn who_only_reads_can_look_at_the_others_as_well(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, false);
    let mira = person("Mira");
    f.knows(&[&mira]);
    f.are_there(vec![is_there(&mira, true)]);
    f.cursors(0, vec![cursor(7, &mira, 3, 3)]);
    f.click("doc-person: Mira, writing");
    f.has_the_card_of("Mira");
    f.has_the_menu_of("doc-person: Mira, writing", "Mira");
}

#[gpui::test]
fn the_menu_key_on_someones_picture_opens_the_same_menu(cx: &mut TestAppContext) {
    let (mut f, _) = with_two(cx);
    f.click("doc-person: Jonas, reading");
    f.keys("escape");
    // From the button beside them, back with the keys.
    let page = f.shell(|s, _, _| s.docs_page().cloned().unwrap());
    page.update_in(f.o.cx, |p, window, cx| p.focus_back_for_tests(window, cx));
    for _ in 0..12 {
        f.keys("tab");
        f.keys("shift-f10");
        if f.offers("Copy username") {
            f.offers_what_a_person_has();
            return;
        }
        if !f.offered().is_empty() {
            f.keys("escape");
        }
    }
    panic!("no menu by key: {:#?}", f.named());
}

#[gpui::test]
fn the_name_at_someones_cursor_is_them_too(cx: &mut TestAppContext) {
    let (mut f, mira) = with_two(cx);
    let at = |f: &mut Fx<'_>| {
        // It's shown while they move.
        f.cursors(0, vec![cursor(7, &mira, 4, 4)]);
        f.cursors(0, vec![cursor(7, &mira, 5, 5)]);
        f.o.cx.update(|window, _| window.refresh());
        f.o.cx.run_until_parked();
        let page = f.shell(|s, _, _| s.docs_page().cloned().unwrap());
        let editor = page.read_with(f.o.cx, |p, cx| p.editor_for_tests(cx).unwrap());
        let names = editor.read_with(f.o.cx, |e, _| e.flags_for_tests());
        names.first().expect("a name is shown").center()
    };
    let there = at(&mut f);
    f.o.cx.simulate_click(there, gpui::Modifiers::none());
    f.o.cx.run_until_parked();
    f.has_the_card_of("Mira");
    let there = at(&mut f);
    f.right_at(there);
    f.offers_what_a_person_has();
    f.keys("escape");
    f.types("x");
    assert_eq!(f.page(), format!("x{RULES}"), "your caret stayed");
}

#[gpui::test]
fn a_name_in_the_text_has_its_persons_menu(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.types("@tom and more\n");
    f.knows_tom();
    f.right_in_text(0, 2);
    f.offers_what_a_person_has();
    // The text has its own menu a step from there, also for the name.
    f.choose("Text…");
    assert!(
        f.offers("Paste") && f.offers("Select all"),
        "{:#?}",
        f.offered()
    );
    assert!(f.offers("View profile") && !f.offers("Block"));
    f.choose("Select all");
    f.types("@tom and more\n");
    f.knows_tom();
    // What's selected is text, whoever it names.
    f.keys("secondary-a");
    f.right_in_text(0, 2);
    assert!(f.offers("Cut") && f.offers("View profile"));
    f.keys("escape");
    f.click("docs-preview");
    f.o.cx.update(|window, _| window.refresh());
    f.o.cx.run_until_parked();
    let at = f.o.cx.debug_bounds("doc-block: @tom and more").unwrap();
    f.right_at(gpui::point(at.left() + gpui::px(8.), at.center().y));
    f.offers_what_a_person_has();
    f.choose("Text…");
    assert!(f.offers("Edit here") && !f.offers("Block"));
}

#[gpui::test]
fn who_wrote_a_comment_has_a_card_and_a_menu(cx: &mut TestAppContext) {
    let ada = person("Ada");
    let mut f = with_comments(cx, true, vec![about_kind(&ada, "Is it?")]);
    f.knows(&[&ada]);
    f.click("docs-comments");
    f.click("doc-comment-by: Ada");
    f.has_the_card_of("Ada");
    f.has_the_menu_of("doc-comment-by: Ada", "Ada");
}

#[gpui::test]
fn who_wrote_a_version_has_a_card_and_a_menu(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let (ada, tom) = (person("Ada"), person("Tom"));
    f.knows(&[&ada, &tom]);
    {
        let mut kept = f.kept.lock().unwrap();
        let version = &mut kept.docs[0][0].summary;
        (version.changed_by, version.authors) = (Some(ada.clone()), vec![ada, tom]);
    }
    f.click("doc-status");
    f.sees_version(1, "Ada and Tom, Today, ");
    // Over the version, where the keys get to them too.
    assert!(f.has("Button", "Ada’s profile"), "{:#?}", f.named());
    f.click("doc-by: Tom");
    f.has_the_card_of("Tom");
    f.has_the_menu_of("doc-by: Tom", "Tom");
    f.has_the_menu_of("doc-row-by: Tom", "Tom");
    assert!(f.has("Heading", "History of House rules"), "nothing opened");
    // Back in the list, the Menu key has the first one's.
    f.click("doc-version-1");
    f.keys("shift-f10");
    f.offers_what_a_person_has();
}

#[gpui::test]
fn the_menu_key_on_a_version_has_who_wrote_that_one(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let (ada, tom) = (person("Ada"), person("Tom"));
    f.knows(&[&ada, &tom]);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.docs[0][0].summary.changed_by = Some(ada);
        kept.save(0, "Mira", "House rules".into(), "New".into());
        kept.docs[0][1].summary.changed_by = Some(tom);
    }
    f.click("doc-status");
    f.sees_version(1, "Ada, Today, ");
    f.keys("down");
    f.keys("shift-f10");
    f.offers_what_a_person_has();
    f.choose("View profile");
    f.has_the_card_of("Ada");
}

#[gpui::test]
fn in_a_narrow_window_too_who_wrote_the_open_version_is_someone_to_press(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let ada = person("Ada");
    f.knows(&[&ada]);
    f.kept.lock().unwrap().docs[0][0].summary.changed_by = Some(ada);
    f.click("doc-status");
    f.sees_version(1, "Ada, Today, ");
    f.is_narrow();
    f.click("doc-row-by: Ada");
    // That opened the version, and no card.
    assert!(f.o.cx.debug_bounds("doc-version-1").is_none());
    f.click("doc-by: Ada");
    f.has_the_card_of("Ada");
}
