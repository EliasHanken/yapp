//! The right-click menu of a page's text, through the whole app.

use gpui::{Modifiers, MouseButton, TestAppContext};
use yapp_domain::DocEdit;
use yapp_protocol::docs::picture_address;

use super::super::{Fx, PICTURE, RULES};
use super::at_rules_live;
use super::comments::with_comments;
use crate::shell_fixture::person;

impl Fx<'_> {
    /// The right button at `letters` further right than the start of the line `down` lines
    /// under the first, in the text that's written.
    fn right_in_text(&mut self, down: usize, byte: usize) {
        let page = self.shell(|s, _, _| s.docs_page().cloned().unwrap());
        let editor = page.read_with(self.o.cx, |p, cx| p.editor_for_tests(cx).unwrap());
        let at = editor.update_in(self.o.cx, |e, window, _| {
            e.point_for_tests(down, byte, window)
        });
        self.right_at(at);
    }

    fn right_at(&mut self, at: gpui::Point<gpui::Pixels>) {
        (self.o.cx).simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        (self.o.cx).simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// The right button in the middle of what's drawn as `what`, or at its left.
    fn right_on(&mut self, what: &'static str) {
        let at = self.o.cx.debug_bounds(what).expect(what);
        let right = gpui::px(30.).min(at.size.width / 2.);
        self.right_at(at.origin + gpui::point(right, at.size.height / 2.));
    }

    /// The menu's items that can be chosen.
    fn offered(&mut self) -> Vec<String> {
        let nodes = crate::a11y_tree::tree(self.o.cx).nodes.into_iter();
        let items = nodes.filter(|n| n.role.starts_with("MenuItem"));
        items.filter_map(|n| n.label).collect()
    }

    fn offers(&mut self, label: &str) -> bool {
        self.offered().iter().any(|item| item == label)
    }

    /// Press the menu's item `label`.
    fn choose(&mut self, label: &str) {
        let selector: &'static str = format!("menu: {label}").leak();
        let at = self.o.cx.debug_bounds(selector);
        let at = at.unwrap_or_else(|| panic!("no {label}: {:#?}", self.offered()));
        self.o.cx.simulate_click(at.center(), Modifiers::none());
        self.o.cx.run_until_parked();
    }
}

#[gpui::test]
fn whats_selected_is_formatted_from_the_menu(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.right_in_text(0, 4);
    assert!(
        f.offers("Paste") && f.offers("Select all"),
        "{:#?}",
        f.offered()
    );
    f.choose("Select all");
    f.right_in_text(0, 4);
    f.choose("Format");
    f.choose("Quote");
    let now = f.written().unwrap();
    assert!(now.starts_with("> Be kind\n\n> Read this"), "{now}");
    f.keys("secondary-z");
    assert_eq!(
        f.written().as_deref(),
        Some(RULES),
        "one step, and the keys are in the text"
    );
}

#[gpui::test]
fn the_menu_opens_at_the_caret_by_key_and_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.keys("shift-f10");
    assert!(f.offers("Format"), "{:#?}", f.named());
    f.keys("escape");
    assert!(!f.offers("Format"));
    f.types("Hi ");
    assert!(f.written().unwrap().starts_with("Hi # Be"));
}

#[gpui::test]
fn a_task_is_ticked_where_its_written_and_where_its_read(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.right_in_text(3, 8);
    f.choose("Mark as done");
    assert!(f.page().contains("- [x] Say hi"));
    f.click("docs-preview");
    f.right_on("doc-block: Done: Say hi");
    f.choose("Mark as not done");
    assert_eq!(f.page(), RULES);
    assert!(f.has("ListItem", "Not done: Say hi"));
}

#[gpui::test]
fn what_others_write_while_the_menu_is_open_isnt_ticked_instead(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.right_in_text(3, 8);
    f.elsewhere(1, DocEdit::replacing(0, 0, "- [ ] New\n"));
    f.choose("Mark as done");
    let now = format!("- [ ] New\n{}", RULES.replace("[ ] Say", "[x] Say"));
    assert_eq!(f.page(), now);
    f.right_in_text(4, 8);
    let hi = now[..now.find("Say").unwrap()].chars().count();
    f.elsewhere(2, DocEdit::replacing(hi, 3, "Yell"));
    f.choose("Mark as not done");
    assert!(f.page().contains("- [x] Yell hi"), "{}", f.page());
    assert!(f.o.says("Someone changed that meanwhile."));
}

#[gpui::test]
fn a_reader_is_offered_nothing_that_changes_the_page(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, false);
    f.right_on("doc-block: Not done: Say hi");
    let part = "Copy this part as Markdown";
    assert!(f.offers(part), "{:#?}", f.offered());
    for not in [
        "Edit here",
        "Mark as done",
        "Format",
        "Insert",
        "Paste",
        "Cut",
    ] {
        assert!(!f.offers(not), "{not}");
    }
    f.choose(part);
    assert_eq!(f.copied().as_deref(), Some("- [ ] Say hi"));
}

#[gpui::test]
fn whoever_may_goes_from_reading_to_writing_right_there(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.click("docs-preview");
    f.right_on("doc-block: Not done: Say hi");
    f.choose("Edit here");
    f.types("Now: ");
    assert!(f.page().contains("\nNow: - [ ] Say hi"), "{}", f.page());
}

#[gpui::test]
fn a_link_is_opened_or_copied(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.right_in_text(5, 12);
    f.choose("Copy link");
    assert_eq!(f.copied().as_deref(), Some("https://a.example"));
    f.right_in_text(5, 12);
    f.choose("Open link");
    assert!(f.o.says("Open a link to a.example?"), "it asks as always");
}

#[gpui::test]
fn a_name_shows_its_card_only_if_its_someones(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    let tom = person("Tom");
    f.knows(&[&tom]);
    f.types("@tom and @nobody\n");
    f.right_in_text(0, 11);
    assert!(f.offers("Comment on the page") && !f.offers("View profile"));
    f.keys("escape");
    f.right_in_text(0, 2);
    f.choose("View profile");
    f.sees("Dialog", "Profile of Tom");
}

#[gpui::test]
fn a_table_gets_a_row(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.keys("secondary-a");
    f.types("|a|b|\n|-|-|\n|c|d|");
    f.right_in_text(2, 1);
    f.choose("Table");
    f.choose("Add a row below");
    f.types("e");
    assert!(f.page().ends_with("|c|d|\n| e |  |"), "{}", f.page());
    f.click("docs-preview");
    // Beside its words, which are none.
    f.right_on("doc-cell-0-5");
    f.choose("Table");
    f.choose("Remove the row");
    assert_eq!(f.page(), "|a|b|\n|-|-|\n|c|d|");
}

#[gpui::test]
fn a_picture_is_opened_as_in_a_message(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, false);
    let client = f.client();
    client.pretend_doc_pictures();
    let doc = f.rules().id;
    let dir = f.o.dir.path().join("served-attachments");
    std::fs::create_dir_all(&dir).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    let picture = image::RgbaImage::from_pixel(8, 6, image::Rgba([9, 9, 9, 255]));
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    std::fs::write(dir.join(format!("doc-{doc}-{PICTURE}")), png.into_inner()).unwrap();
    let line = format!("![The way in]({})\n", picture_address(PICTURE));
    f.elsewhere(1, DocEdit::replacing(0, 0, line));
    f.sees("Image", "The way in");
    f.right_on("doc-picture-0");
    for does in ["Copy image", "Save…"] {
        assert!(f.offers(does), "{:#?}", f.offered());
    }
    f.choose("Open");
    let opened = crate::form::testing::run_jobs_until(&f.o.rt, f.o.cx, |cx| {
        crate::a11y_tree::tree(cx).has("Dialog", "Image: The way in.png")
    });
    assert!(opened, "{:#?}", f.named());
}
