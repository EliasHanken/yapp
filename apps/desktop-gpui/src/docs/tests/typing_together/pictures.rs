//! The ways a picture gets into a page people type in: from the menu, and dropped. Pasting one is
//! in `typing_together.rs`.

use std::path::PathBuf;

use gpui::{ExternalPaths, FileDropEvent, Modifiers, Pixels, Point, TestAppContext};
use yapp_picture_notes::{Kind, samples::plain};
use yapp_protocol::docs::picture_address;

use super::super::{Fx, PICTURE, RULES};
use super::at_rules_live;

/// A picture in a folder of its own, for as long as that's held.
fn cave_map() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cave_map.png");
    std::fs::write(&file, plain(Kind::Png)).unwrap();
    (dir, file)
}

fn cave() -> String {
    format!("![cave map]({})", picture_address(PICTURE))
}

impl Fx<'_> {
    /// Insert › Picture…, from the menu that's open.
    pub(super) fn inserts_a_picture(&mut self) {
        self.keys("shift-f10");
        self.choose("Insert");
        self.choose("Picture…");
    }

    fn in_text(&mut self, line: usize, byte: usize) -> Point<Pixels> {
        let page = self.shell(|s, _, _| s.docs_page().cloned().unwrap());
        let editor = page.read_with(self.o.cx, |p, cx| p.editor_for_tests(cx).unwrap());
        editor.update_in(self.o.cx, |e, window, _| {
            e.point_for_tests(line, byte, window)
        })
    }

    fn drops(&mut self, file: PathBuf, position: Point<Pixels>) {
        let paths = ExternalPaths(vec![file].into());
        let cx = &mut *self.o.cx;
        // On its way to the file: after a key alone nothing is under the pointer for GPUI.
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.simulate_event(FileDropEvent::Entered { position, paths });
        cx.simulate_event(FileDropEvent::Submit { position });
        cx.run_until_parked();
    }

    /// Files wait in a channel's composer.
    fn channel_has_files(&mut self) -> bool {
        self.shell(|s, _, _| !s.composer.model().attachments().is_empty())
    }
}

#[gpui::test]
fn a_picture_from_the_menu_stands_under_the_line_that_was_pressed(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let (_dir, file) = cave_map();
    // In the middle of a word, with nothing selected.
    f.right_in_text(0, 4);
    f.choose("Insert");
    f.choose("Picture…");
    f.o.cx.simulate_path_prompt_response(|_| Some(vec![file]));
    f.comes_to(&RULES.replace("# Be kind", &format!("# Be kind\n{}", cave())));
    f.types(", level 2");
    assert!(f.page().contains("![cave map, level 2]"), "{}", f.page());
}

#[gpui::test]
fn without_a_connection_the_menu_offers_no_picture(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.client().pretend_docs_disconnected();
    f.o.cx.run_until_parked();
    f.right_in_text(0, 4);
    f.choose("Insert");
    assert!(f.offers("Table") && !f.offers("Picture…"));
}

#[gpui::test]
fn a_picture_is_dropped_under_the_line_it_was_let_go_on(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let (_dir, file) = cave_map();
    let at = f.in_text(2, 9);
    f.drops(file.clone(), at);
    let line = "- [x] Read this";
    let now = RULES.replace(line, &format!("{line}\n{}", cave()));
    f.comes_to(&now);
    assert!(!f.channel_has_files());
    f.keys("secondary-z");
    assert_eq!(f.page(), RULES, "one step to undo");
    // Under the text it goes to the end.
    let under = f.o.cx.debug_bounds("doc-under-text").unwrap().center();
    f.drops(file, under);
    f.comes_to(&format!("{RULES}\n{}\n", cave()));
}

/// The channel you were in before is still behind it.
#[gpui::test]
fn a_file_dropped_beside_a_pages_text_goes_into_no_message(cx: &mut TestAppContext) {
    let (_dir, file) = cave_map();
    let mut f = at_rules_live(cx, false);
    let at = f.o.cx.debug_bounds("doc-live").unwrap().center();
    f.drops(file.clone(), at);
    f.is_told("Drop a picture on the text of a page you can write in.");
    f.keys("escape");
    let at = f.o.cx.debug_bounds("docs-list").unwrap().center();
    f.drops(file, at);
    assert!(!f.channel_has_files());
    assert_eq!(f.page(), RULES);
}
