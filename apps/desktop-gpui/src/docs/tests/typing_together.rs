//! The page people type in together, through the whole app: the server's answers are pretended
//! (`pretend_doc_opened`), so what's written here stays unsent.

mod comments;
mod mentions;
mod people;
mod pictures;
mod right_click;
mod saved;

use gpui::TestAppContext;
use yapp_client_core::ClientHandle;
use yapp_client_core::live_docs::WhyCopied;
use yapp_domain::{DocEdit, DocEditId, DocId};
use yapp_protocol::docs::{DocSummaryDto, picture_address};
use yapp_protocol::docs_live::{
    DocCursorDto, DocCursors, DocEdited, DocEditedDto, DocOpenDto, DocPeople, DocPeopleChanged,
    DocPersonDto, DocSelection, DocsOpen, OpenDocResponse,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::UserDto;

use super::{Fx, PICTURE, RULES, copied_picture, gamers};
use crate::a11y_tree;
use crate::shell_fixture::person;

/// The server had `about` with `text` in it when it was opened.
fn answer(about: &DocSummaryDto, may_change: bool, number: u64, text: &str) -> OpenDocResponse {
    OpenDocResponse {
        doc: DocSummaryDto {
            may_change: Some(may_change),
            ..about.clone()
        },
        number,
        text: Some(text.to_owned()),
        edits: Vec::new(),
        device: 1,
        people: DocPeople {
            people: Vec::new(),
            more: 0,
            beat_ms: 150,
        },
        cursors: Vec::new(),
    }
}

/// `person` has the page open.
fn is_there(person: &UserDto, may_change: bool) -> DocPersonDto {
    DocPersonDto {
        user_id: person.id,
        may_change,
    }
}

fn cursor(device: u32, person: &UserDto, from: usize, to: usize) -> DocCursorDto {
    DocCursorDto {
        device,
        user_id: person.id,
        at: DocSelection { from, to },
    }
}

impl Fx<'_> {
    /// This device knows who these are.
    fn knows(&mut self, people: &[&UserDto]) {
        let cache = self.client().cache_for_tests();
        for person in people {
            self.o
                .rt
                .block_on(cache.store_user((*person).clone()))
                .unwrap();
        }
    }

    /// These have House rules open.
    fn are_there(&mut self, people: Vec<DocPersonDto>) {
        self.are_there_and(people, 0);
    }

    /// These do, and `more` who aren't named.
    fn are_there_and(&mut self, people: Vec<DocPersonDto>, more: u32) {
        let doc_id = self.rules().id;
        self.said(ServerFrame::DocPeople(DocPeopleChanged {
            doc_id,
            people: DocPeople {
                people,
                more,
                beat_ms: 150,
            },
        }));
    }

    fn cursors(&mut self, number: u64, cursors: Vec<DocCursorDto>) {
        let doc_id = self.rules().id;
        self.said(ServerFrame::DocCursors(DocCursors {
            doc_id,
            number,
            cursors,
            gone: Vec::new(),
        }));
    }

    fn client(&mut self) -> ClientHandle {
        self.shell(|s, _, _| s.client.clone())
    }

    pub(super) fn rules(&self) -> DocSummaryDto {
        let kept = self.kept.lock().unwrap();
        kept.docs[0].last().unwrap().summary.clone()
    }

    /// The server has typing together, and hasn't answered about House rules yet.
    pub(super) fn pretend_live(&mut self) {
        // Any doc: from then on the server has it.
        let mut other = answer(&self.rules(), true, 0, "");
        other.doc.id = DocId::new();
        self.client().pretend_doc_opened(other.doc.id, other);
    }

    /// The server has typing together, and says that House rules is `text`.
    pub(super) fn opened(&mut self, may_change: bool, number: u64, text: &str) {
        let answer = answer(&self.rules(), may_change, number, text);
        let id = answer.doc.id;
        self.client().pretend_doc_opened(id, answer);
        self.o.cx.run_until_parked();
    }

    pub(super) fn said(&mut self, frame: ServerFrame) {
        let client = self.client();
        self.o.rt.block_on(client.pretend_server_says(frame));
        self.o.cx.run_until_parked();
    }

    /// Someone else's edit, the `number`th.
    pub(super) fn elsewhere(&mut self, number: u64, edit: DocEdit) {
        let doc_id = self.rules().id;
        self.said(ServerFrame::DocEdited(DocEdited {
            doc_id,
            number,
            edits: vec![DocEditedDto {
                number,
                id: DocEditId::new(),
                user_id: None,
                edit,
            }],
        }));
    }

    /// The page's text as it would be sent.
    pub(super) fn page(&mut self) -> String {
        let (client, id) = (self.client(), self.rules().id);
        let _in = self.o.rt.enter();
        client.open_doc(id).text()
    }

    /// What's in the editor.
    pub(super) fn written(&mut self) -> Option<String> {
        let tree = crate::a11y_tree::tree(self.o.cx);
        let field = tree.nodes.iter().find(|n| n.role == "MultilineTextInput")?;
        field.value.clone()
    }
}

const SAVED: &str = "Saved just now by Ada. Version 1.";

/// House rules, open for typing together.
fn at_rules_live(cx: &mut TestAppContext, may_change: bool) -> Fx<'_> {
    let mut f = gamers(cx, may_change);
    f.pretend_live();
    f.at_docs();
    f.click("doc-House rules");
    f.opened(may_change, 0, RULES);
    f
}

#[gpui::test]
fn why_theres_no_page_to_see_is_said_once(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.pretend_live();
    f.at_docs();
    f.click("doc-House rules");
    f.client().pretend_docs_disconnected();
    let why = "The page opens as soon as the server answers.";
    f.sees("Status", &format!("Not connected. {why}"));
    assert_eq!(a11y_tree::tree(f.o.cx).times_said(why), 1);
}

#[gpui::test]
fn you_type_straight_into_a_page_without_edit_or_save(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    assert!(
        !f.has("Button", "Edit") && !f.has("Button", "Save"),
        "{:#?}",
        f.named()
    );
    assert!(f.has("Button", SAVED), "{:#?}", f.named());
    f.types("First. ");
    let now = format!("First. {RULES}");
    assert_eq!(f.written().as_deref(), Some(now.as_str()));
    assert_eq!(f.page(), now);
    assert!(f.has("Label", "Saving…"), "{:#?}", f.named());
    assert_eq!(f.texts(), [RULES], "it isn't saved as a whole");
}

#[gpui::test]
fn someone_who_may_only_read_sees_the_page_change(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, false);
    f.sees("Heading", "Be kind");
    assert_eq!(f.written(), None);
    f.types("x");
    f.elsewhere(1, DocEdit::replacing(2, 7, "Be nice"));
    assert!(f.has("Heading", "Be nice"), "{:#?}", f.named());
    assert!(!f.has("Button", SAVED) && !f.has("Button", "Preview"));
    assert_eq!(f.page(), RULES.replace("Be kind", "Be nice"));
}

#[gpui::test]
fn what_others_write_leaves_your_caret_and_your_undo(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.types("Mine");
    f.elsewhere(1, DocEdit::replacing(2, 0, "👩‍💻 "));
    f.types(".");
    assert_eq!(f.page(), RULES.replace("# Be", "Mine.# 👩‍💻 Be"));
    f.keys("secondary-z");
    f.keys("secondary-z");
    assert_eq!(f.page(), RULES.replace("# Be", "# 👩‍💻 Be"));
    assert_eq!(f.written(), Some(f.page()));
}

#[gpui::test]
fn how_it_reads_is_one_press_away_and_goes_on_changing(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.click("docs-preview");
    assert!(f.has("Heading", "Be kind") && f.has("Button", "Write"));
    f.elsewhere(1, DocEdit::replacing(2, 0, "Please "));
    assert!(f.has("Heading", "Please Be kind"));
    f.click("docs-preview");
    f.types("x");
    assert!(f.page().starts_with("x# Please"));
}

#[gpui::test]
fn a_page_thats_gone_says_so(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let doc_id = f.rules().id;
    // Over means: ask again. Meanwhile what was there stays.
    f.said(ServerFrame::DocOver { doc_id });
    assert_eq!(f.written().as_deref(), Some(RULES));
    f.opened(false, 1, "# Closed");
    assert!(f.has("Heading", "Closed"), "{:#?}", f.named());
    assert_eq!(f.written(), None, "only to read now");
    f.opened(true, 1, "# Closed");
    f.types("x");
    assert_eq!(
        f.written().as_deref(),
        Some("x# Closed"),
        "and the keys are in it again"
    );
}

#[gpui::test]
fn going_elsewhere_closes_the_page_and_coming_back_opens_it(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.types("Kept ");
    f.click("row-plans");
    f.click("open-docs");
    assert_eq!(
        f.written(),
        Some(format!("Kept {RULES}")),
        "{:#?}",
        f.named()
    );
    f.keys("escape");
    f.sees("TreeItem", "House rules. Ada, just now");
    f.click("doc-House rules");
    assert_eq!(f.written(), Some(format!("Kept {RULES}")));
}

#[gpui::test]
fn its_history_is_a_step_away_and_the_page_goes_on(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.types("New ");
    f.at_the_history();
    f.sees_version(1, "Ada, ");
    f.elsewhere(1, DocEdit::replacing(0, 0, "Theirs "));
    f.keys("escape");
    assert_eq!(f.written(), Some(format!("New Theirs {RULES}")));
    f.types("er ");
    assert_eq!(f.page(), format!("New er Theirs {RULES}"));
}

#[gpui::test]
fn a_page_thats_open_goes_on_when_the_server_gets_typing_together(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    assert!(f.has("Button", "Edit"), "an older server");
    let mut other = answer(&f.rules(), true, 0, "");
    other.doc.id = DocId::new();
    f.client().pretend_doc_opened(other.doc.id, other);
    f.shell(|s, _, cx| s.docs_changed(cx));
    f.opened(true, 0, RULES);
    assert!(!f.has("Button", "Edit"), "{:#?}", f.named());
    assert_eq!(f.written().as_deref(), Some(RULES));
}

#[gpui::test]
fn what_a_reader_reads_stays_in_place_while_others_write_over_it(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, false);
    let long: Vec<String> = (0..80).map(|n| format!("Paragraph {n}")).collect();
    f.opened(false, 1, &long.join("\n\n"));
    let scroll = f.shell(|s, _, cx| s.docs_page().unwrap().read(cx).scroll_for_tests(cx));
    scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-900.)));
    let settle = |f: &mut Fx<'_>| {
        for _ in 0..3 {
            f.o.cx.update(|window, _| window.refresh());
            f.o.cx.run_until_parked();
        }
    };
    settle(&mut f);
    let top = |f: &mut Fx<'_>| {
        let at = f.o.cx.debug_bounds("doc-block: Paragraph 50");
        at.expect("drawn").top()
    };
    let was = top(&mut f);
    f.elsewhere(2, DocEdit::replacing(0, 0, "New\n\nand more of it\n\n"));
    settle(&mut f);
    assert_eq!(top(&mut f), was);
    f.elsewhere(3, DocEdit::replacing(0, 5, ""));
    settle(&mut f);
    assert_eq!(top(&mut f), was);
}

impl Fx<'_> {
    /// Wait until the editor has `text`.
    fn comes_to(&mut self, text: &str) {
        let came = crate::form::testing::run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            let tree = crate::a11y_tree::tree(cx);
            let mut fields = tree.nodes.iter();
            let field = fields.find(|n| n.role == "MultilineTextInput");
            field.and_then(|f| f.value.as_deref()) == Some(text)
        });
        assert!(came, "not {text:?} but {:?}", self.written());
    }
}

#[gpui::test]
fn a_picture_added_in_a_live_page_is_there_for_who_reads(cx: &mut TestAppContext) {
    use yapp_picture_notes::{Kind, samples::plain};
    let mut f = at_rules_live(cx, true);
    let dir = tempfile::tempdir().unwrap();
    let chosen = dir.path().join("cave_map.png");
    std::fs::write(&chosen, plain(Kind::Png)).unwrap();
    f.inserts_a_picture();
    f.o.cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    let to = picture_address(PICTURE);
    f.comes_to(&format!("![cave map]({to})\n{RULES}"));
    f.types(", level 2");
    assert_eq!(f.page(), format!("![cave map, level 2]({to})\n{RULES}"));
    f.click("docs-preview");
    // This server keeps none, so its place says so.
    f.sees("Image", "Not in this page any more: cave map, level 2");
}

#[gpui::test]
fn a_picture_someone_else_adds_comes_while_you_read(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, false);
    assert!(!f.has("Button", "Add a picture"), "you only read");
    let line = format!("![The way in]({})\n", picture_address(PICTURE));
    f.elsewhere(1, DocEdit::replacing(0, 0, line));
    f.sees("Image", "Not in this page any more: The way in");
}

#[gpui::test]
fn a_picture_is_pasted_straight_into_a_live_page(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    copied_picture(&mut f, None);
    f.keys("cmd-v");
    f.comes_to(&format!("![]({})\n{RULES}", picture_address(PICTURE)));
    f.keys("secondary-z");
    assert_eq!(f.page(), RULES, "one step to undo");
}

#[gpui::test]
fn what_others_type_while_a_picture_is_sent_stays_and_so_does_its_place(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.keys("end");
    f.kept.lock().unwrap().slow = Some(Default::default());
    copied_picture(&mut f, None);
    f.keys("cmd-v");
    f.sees("Label", "Adding a picture…");
    f.types(" to all");
    f.elsewhere(1, DocEdit::replacing(0, 0, "👋🏽 Hello\n"));
    f.elsewhere(2, DocEdit::replacing(RULES.chars().count() + 9, 0, "!"));
    assert!(f.has("Label", "Adding a picture…"));
    f.kept.lock().unwrap().slow = None;
    let line = format!("# Be kind\n![]({})\n to all\n", picture_address(PICTURE));
    let theirs = format!("👋🏽 Hello\n{RULES}!");
    f.comes_to(&theirs.replace("# Be kind\n", &line));
    f.types(".");
    assert!(
        f.page().contains("\n to all.\n"),
        "the caret stayed: {}",
        f.page()
    );
}

#[gpui::test]
fn without_a_connection_you_go_on_writing_and_a_picture_has_to_wait(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.client().pretend_docs_disconnected();
    f.o.cx.run_until_parked();
    let says = "Not connected. What you write is kept here.";
    assert!(f.has("Status", says), "{:#?}", f.named());
    f.types("On ");
    assert_eq!(f.page(), format!("On {RULES}"));
    copied_picture(&mut f, None);
    f.keys("cmd-v");
    let says = "A picture needs the connection. Add it when you’re connected again.";
    let named = f.named();
    assert!(named.iter().any(|n| n.contains(says)), "{named:#?}");
}

impl Fx<'_> {
    /// House rules was opened here `hours` ago, and said `text`. Without a connection, it's opened
    /// again.
    fn at_kept_rules(&mut self, may_change: bool, text: &str, hours: i64) {
        let doc = DocSummaryDto {
            may_change: Some(may_change),
            ..self.rules()
        };
        let then = time::OffsetDateTime::now_utc().unix_timestamp() - hours * 3600;
        let client = self.client();
        let kept = client.pretend_doc_kept(doc, text, then * 1000);
        self.o.rt.block_on(kept);
        self.pretend_live();
        self.at_docs();
        self.click("doc-House rules");
    }

    /// What says that there's no connection.
    fn not_connected(&mut self) -> String {
        let named = self.named().into_iter();
        let mut says = named.filter(|n| n.starts_with("Status Not connected"));
        says.next().unwrap_or_default()
    }
}

#[gpui::test]
fn a_page_opened_lately_is_read_without_a_connection(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_kept_rules(true, "# Be kind\nAlways.", 24 * 400);
    let says = f.not_connected();
    let from = says
        .strip_prefix("Status Not connected. This is from ")
        .unwrap();
    // The day it's from, and what can't be done.
    let (day, then) = from.split_once(". ").unwrap();
    assert!(day.contains(", ") && day.contains(" 20"), "{day}");
    assert_eq!(then, "You can write here once you’re connected.");
    f.sees("Heading", "Be kind");
    assert_eq!(f.written(), None, "nothing to write in");
    let is_offered = ["Write", "Preview"].map(|name| f.has("Button", name));
    assert_eq!(is_offered, [false; 2], "{:#?}", f.named());
    f.types("x");
    assert_eq!(f.page(), "# Be kind\nAlways.");

    // The connection is back, and somebody wrote in it meanwhile.
    f.opened(true, 4, "# Be very kind\nAlways.");
    assert_eq!(f.written().as_deref(), Some("# Be very kind\nAlways."));
    assert_eq!(f.not_connected(), "");
    f.types("x");
    assert_eq!(f.page(), "x# Be very kind\nAlways.", "the keys are in it");
}

#[gpui::test]
fn who_only_reads_a_kept_page_isnt_told_of_writing(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.at_kept_rules(false, "Be kind.", 0);
    let says = f.not_connected();
    let from = says
        .strip_prefix("Status Not connected. This is from ")
        .unwrap();
    assert!(
        from.len() == "18:02.".len() && from.ends_with('.'),
        "{from}"
    );
}

#[gpui::test]
fn a_kept_page_thats_gone_goes_while_its_read(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_kept_rules(true, "# Only for some", 1);
    f.sees("Heading", "Only for some");
    f.client().pretend_doc_gone(f.rules().id);
    f.o.cx.run_until_parked();
    assert!(!f.has("Heading", "Only for some"), "{:#?}", f.named());
    let says = "This page isn’t here any more. Someone deleted it, or you can’t see it now.";
    assert!(f.has("Status", says), "{:#?}", f.named());
}

impl Fx<'_> {
    /// From the page people type in, by its menu.
    pub(super) fn at_the_history(&mut self) {
        self.click("docs-more");
        self.keys("end enter");
        self.sees("Heading", "History of House rules");
    }
}

#[gpui::test]
fn a_live_pages_buttons_are_icons_in_a_wide_window_too(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.o.cx
        .simulate_resize(gpui::size(gpui::px(1600.), gpui::px(800.)));
    for (button, name) in [
        ("docs-preview", "Preview"),
        ("docs-more", "Menu for House rules"),
    ] {
        let at = f.o.cx.debug_bounds(button).expect(button);
        assert_eq!(at.size.width, at.size.height, "{button} is an icon");
        assert!(f.has("Button", name), "no {name}: {:#?}", f.named());
    }
    // What's seldom needed is in the menu alone.
    for button in ["docs-copy", "docs-history"] {
        assert!(f.o.cx.debug_bounds(button).is_none(), "{button}");
    }
    f.at_the_history();
}

#[gpui::test]
fn in_the_narrowest_window_a_live_pages_buttons_are_inside_it(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let wide = gpui::px(crate::NARROWEST_WINDOW);
    f.o.cx.simulate_resize(gpui::size(wide, gpui::px(400.0)));
    for button in ["docs-preview", "docs-more"] {
        let at = f.o.cx.debug_bounds(button).expect(button);
        assert!(at.right() <= wide, "{button} ends at {:?}", at.right());
    }
    f.click("docs-more");
    for what in ["Rename", "Delete", "Copy as Markdown"] {
        assert!(f.has("MenuItem", what), "no {what}: {:#?}", f.named());
    }
    f.keys("end enter");
    f.sees("Heading", "History of House rules");
}

/// What was typed last is on its way to the disk or the server.
#[gpui::test]
fn quitting_waits_until_the_client_has_closed(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let client = f.client();
    f.types("Last words");
    assert!(client.doc_copies().is_ok(), "it can be read");
    f.o.cx.update(|_, cx| crate::quitting::close_the_client(cx));
    // The client tells the window as it closes, from a thread of its own.
    f.o.cx.executor().allow_parking();
    let (rt, cx) = (&f.o.rt, &mut *f.o.cx);
    let (done, is_done) = tokio::sync::oneshot::channel::<()>();
    std::thread::scope(|threads| {
        threads.spawn(|| rt.block_on(is_done));
        TestAppContext::update(cx, |cx| cx.shutdown());
        done.send(()).unwrap();
    });
    assert!(client.doc_copies().is_err(), "it's closed");
}

/// Quitting keeps it, and signing out deletes it.
#[gpui::test]
fn whats_unsent_in_a_live_page_is_only_asked_about_when_signing_out(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.shell(|s, window, cx| s.ask_to_sign_out(window, cx));
    assert!(!f.warns("in Docs"));
    f.keys("escape");
    f.types("New ");
    let quit = std::rc::Rc::new(std::cell::Cell::new(false));
    let quits = quit.clone();
    f.shell(|s, window, cx| s.before_quitting(window, cx, move |_, _| quits.set(true)));
    assert!(quit.get(), "without a question");
    f.shell(|s, window, cx| s.ask_to_sign_out(window, cx));
    assert!(f.warns("What you wrote last in Docs isn't saved"));
}

#[gpui::test]
fn what_undo_would_put_in_twice_is_forgotten_when_the_page_is_read_anew(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    for _ in 0..9 {
        f.keys("delete");
    }
    assert_eq!(f.page(), RULES.replace("# Be kind", ""));
    // It couldn't be joined: the page is there as the server has it.
    f.opened(true, 2_000, RULES);
    assert_eq!(f.written().as_deref(), Some(RULES));
    f.keys("secondary-z");
    assert_eq!(f.page(), RULES);
    f.types("x");
    f.keys("secondary-z");
    assert_eq!(f.page(), RULES, "and undo goes on from here");
}

#[gpui::test]
fn the_header_shows_who_else_has_the_page_open(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    assert!(f.o.cx.debug_bounds("doc-people").is_none(), "nobody else");
    let (mira, jonas) = (person("Mira"), person("Jonas"));
    f.knows(&[&mira, &jonas]);
    let you = f.client().user();
    f.are_there(vec![
        is_there(&you, true),
        is_there(&mira, true),
        is_there(&jonas, false),
    ]);
    f.cursors(0, vec![cursor(7, &mira, 2, 9)]);
    assert!(
        f.has("Group", "Here now: Mira, writing. Jonas, reading."),
        "{:#?}",
        f.named()
    );
    assert!(f.has("Button", "Mira, writing") && f.has("Button", "Jonas, reading"));
    // The server is asked anew for a moment: they're still there.
    let doc_id = f.rules().id;
    f.said(ServerFrame::DocOver { doc_id });
    assert!(f.has("Button", "Mira, writing"), "{:#?}", f.named());
}

#[gpui::test]
fn more_than_five_are_counted_and_still_named(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.o.cx
        .simulate_resize(gpui::size(gpui::px(1200.), gpui::px(700.)));
    let people: Vec<UserDto> = (0..8).map(|n| person(&format!("P{n}"))).collect();
    f.knows(&people.iter().collect::<Vec<_>>());
    f.are_there(people.iter().map(|p| is_there(p, false)).collect());
    assert!(f.has("Button", "P4, reading") && !f.has("Button", "P5, reading"));
    let rest = "P5, reading. P6, reading. P7, reading.";
    assert!(f.has("Label", rest), "{:#?}", f.named());
    // The server names only so many.
    f.are_there_and(people.iter().map(|p| is_there(p, false)).collect(), 70);
    let rest = "P5, reading. P6, reading. P7, reading. And 70 more.";
    assert!(f.has("Label", rest), "{:#?}", f.named());
    f.are_there_and(vec![is_there(&people[0], false)], 70);
    assert!(f.has("Label", "And 70 more."), "{:#?}", f.named());
}

#[gpui::test]
fn pressing_someone_goes_to_where_they_write_and_your_caret_stays(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let long: Vec<String> = (0..200).map(|n| format!("Paragraph {n}")).collect();
    let long = long.join("\n");
    f.opened(true, 1, &long);
    let mira = person("Mira");
    f.knows(&[&mira]);
    f.are_there(vec![is_there(&mira, true)]);
    let end = long.chars().count();
    f.cursors(1, vec![cursor(7, &mira, end, end)]);
    let scroll = f.shell(|s, _, cx| s.docs_page().unwrap().read(cx).scroll_for_tests(cx));
    assert_eq!(scroll.offset().y, gpui::px(0.));
    f.click("doc-person: Mira, writing");
    assert!(
        scroll.offset().y < gpui::px(-1000.),
        "{:?}",
        scroll.offset()
    );
    // Their card is there too. Once it's closed you write on.
    f.sees("Dialog", "Profile of Mira");
    f.keys("escape");
    f.types("x");
    assert!(f.page().starts_with("xParagraph 0"));
}

#[gpui::test]
fn the_list_shows_who_has_which_page_open(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.click("docs-tree-button");
    let (mira, you) = (person("Mira"), f.client().user());
    f.knows(&[&mira]);
    let open_and = |f: &mut Fx<'_>, people: Vec<yapp_domain::UserId>, more| {
        let docs = vec![DocOpenDto {
            doc_id: f.rules().id,
            people,
            more,
        }];
        f.said(ServerFrame::DocsOpen(DocsOpen {
            workspace_id: f.ws,
            docs,
        }));
    };
    let open = |f: &mut Fx<'_>, people| open_and(f, people, 0);
    open(&mut f, vec![mira.id]);
    f.keys("escape");
    let row = "House rules. Ada, just now";
    assert!(
        f.has("TreeItem", row),
        "not told while it isn't shown: {:#?}",
        f.named()
    );
    open(&mut f, vec![you.id, mira.id]);
    assert!(
        f.has("TreeItem", &format!("{row}. Open now: Mira")),
        "{:#?}",
        f.named()
    );
    open_and(&mut f, vec![you.id, mira.id], 70);
    assert!(
        f.has("TreeItem", &format!("{row}. Open now: Mira, and 70 more")),
        "{:#?}",
        f.named()
    );
    open(&mut f, vec![you.id]);
    assert!(f.has("TreeItem", row), "you know where you are");
}

impl Fx<'_> {
    /// What was written in House rules couldn't be joined with it.
    pub(super) fn copied_beside(&mut self, text: &str, why: WhyCopied) {
        let (client, id) = (self.client(), self.rules().id);
        self.o
            .rt
            .block_on(client.pretend_doc_copy(id, "House rules", text, why));
        self.o.cx.run_until_parked();
    }
}

#[gpui::test]
fn what_couldnt_be_joined_is_your_copy_to_see_take_and_discard(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.copied_beside("# Mine\n\nwords", WhyCopied::TooLate);
    let why = "You were away too long for what you wrote to be put in this page. Your copy has it.";
    assert!(f.has("Status", why), "{:#?}", f.named());
    f.click("doc-copy-take");
    assert_eq!(f.copied().as_deref(), Some("# Mine\n\nwords"));
    f.click("doc-copy-see");
    assert!(f.has("Heading", "Your copy of House rules") && f.has("Heading", "Mine"));
    f.keys("escape");
    assert_eq!(f.written().as_deref(), Some(RULES), "back in the page");
    f.click("doc-copy-drop");
    assert!(f.warns("nowhere else"));
    f.keys("escape");
    assert!(f.has("Status", why), "it stays");
    f.click("doc-copy-see");
    f.click("doc-copy-discard");
    f.keys("tab enter");
    f.gone("Heading", "Your copy of House rules");
    assert!(!f.has("Status", why));
    assert_eq!(f.written().as_deref(), Some(RULES), "{:#?}", f.named());
    assert!(f.client().doc_copies().unwrap().is_empty());
}

#[gpui::test]
fn who_writes_a_page_too_long_is_told_at_once(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.types("Mine");
    f.copied_beside(&format!("Mine{RULES}"), WhyCopied::Refused);
    let why = "The server didn’t take what you wrote last, perhaps because the page is too long \
               now. Your copy has it.";
    f.sees("Status", why);
    assert!(
        f.written().is_some(),
        "and the page is still there to type in"
    );
}

#[gpui::test]
fn your_copy_of_a_page_thats_gone_is_over_the_list(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.copied_beside("Mine", WhyCopied::Gone);
    f.keys("escape");
    let why = "House rules: You don’t have this page any more, and what you wrote last isn’t in it. Your copy has it.";
    assert!(f.has("Status", why), "{:#?}", f.named());
    f.click("doc-copy-see");
    assert!(f.has("Paragraph", "Mine"), "{:#?}", f.named());
    f.keys("escape");
    assert!(f.has("Heading", "Docs"));
}

#[gpui::test]
fn a_copy_is_said_where_docs_isnt_shown(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.click("row-plans");
    f.copied_beside("Mine", WhyCopied::Unreadable);
    f.is_told(
        "What you wrote in House rules isn’t all in it. Your copy is above the list in Docs.",
    );
}

#[gpui::test]
fn a_page_that_opens_to_you_while_you_read_can_be_typed_in_where_you_are(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, false);
    let long: Vec<String> = (0..200).map(|n| format!("Paragraph {n}")).collect();
    f.opened(false, 1, &long.join("\n\n"));
    assert_eq!(f.written(), None, "only to read");
    let scroll = f.shell(|s, _, cx| s.docs_page().unwrap().read(cx).scroll_for_tests(cx));
    let place = gpui::point(gpui::px(0.), gpui::px(-900.));
    scroll.set_offset(place);
    let you = f.client().user();
    f.are_there(vec![is_there(&you, true)]);
    assert!(f.written().is_some(), "{:#?}", f.named());
    assert_eq!(scroll.offset(), place);
    // And the other way.
    f.are_there(vec![is_there(&you, false)]);
    assert_eq!(f.written(), None);
    assert_eq!(scroll.offset(), place);
}

impl Fx<'_> {
    /// What was written in `title`, another page than House rules, couldn't be joined with it.
    fn copied_beside_another(&mut self, title: &str) {
        let client = self.client();
        let copy = client.pretend_doc_copy(DocId::new(), title, "Mine", WhyCopied::TooLate);
        self.o.rt.block_on(copy);
        self.o.cx.run_until_parked();
    }

    pub(super) fn toast(&mut self) -> Option<String> {
        self.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()))
    }

    /// Until the page has `text` in it.
    fn page_gets(&mut self, text: &str) {
        let (client, id) = (self.client(), self.rules().id);
        let (rt, cx) = (&self.o.rt, &mut *self.o.cx);
        let came = crate::form::testing::run_jobs_until(rt, cx, |_| {
            let _in = rt.enter();
            client.open_doc(id).text().contains(text)
        });
        assert!(came, "no {text:?} in {:?}", self.page());
    }
}

#[gpui::test]
fn a_copy_is_said_wherever_in_docs_it_cant_be_seen(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.copied_beside("Mine", WhyCopied::TooLate);
    assert_eq!(f.toast(), None, "it's on the page");
    let says = |title: &str| {
        Some(format!(
            "What you wrote in {title} isn’t all in it. Your copy is above the list in Docs."
        ))
    };
    f.copied_beside_another("Join");
    assert_eq!(f.toast(), says("Join"), "another page is open");
    f.at_the_history();
    f.copied_beside("More", WhyCopied::Refused);
    assert_eq!(f.toast(), says("House rules"), "its history is open");
    f.keys("escape escape");
    f.copied_beside_another("Plans");
    assert_eq!(f.toast(), says("House rules"), "over the list all are seen");
}

#[gpui::test]
fn discarding_a_copy_says_nothing_about_the_others(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.copied_beside("Mine", WhyCopied::TooLate);
    f.copied_beside("Mine too", WhyCopied::TooLate);
    f.click("row-plans");
    let client = f.client();
    let oldest = client.doc_copies().unwrap().pop().unwrap().id;
    f.o.rt.block_on(client.forget_doc_copy(oldest)).unwrap();
    f.o.cx.run_until_parked();
    assert_eq!(f.toast(), None);
}

#[gpui::test]
fn your_copy_can_be_reached_once_youre_in_no_workspace(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.click("row-plans");
    f.shell(|s, _, cx| {
        s.workspaces.clear();
        s.docs_changed(cx);
        cx.notify();
    });
    assert!(!f.has("Button", "Docs"), "nothing is there");
    f.copied_beside("Mine", WhyCopied::Gone);
    f.click("open-docs");
    f.click("doc-copy-see");
    assert!(f.has("Paragraph", "Mine"), "{:#?}", f.named());
    f.click("doc-copy-discard");
    f.keys("tab enter");
    f.gone("Button", "Docs");
}

#[gpui::test]
fn a_picture_on_its_way_is_put_in_after_you_left_the_page(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.keys("end");
    f.kept.lock().unwrap().slow = Some(Default::default());
    copied_picture(&mut f, None);
    f.keys("cmd-v");
    f.sees("Label", "Adding a picture…");
    f.keys("escape");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
    f.elsewhere(1, DocEdit::replacing(0, 0, "Theirs\n"));
    f.kept.lock().unwrap().slow = None;
    f.page_gets(&format!(
        "Theirs\n# Be kind\n![]({})\n",
        picture_address(PICTURE)
    ));
    assert_eq!(f.toast(), None);
}

#[gpui::test]
fn a_picture_that_couldnt_be_sent_is_said_after_you_left_the_page(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        (kept.slow, kept.lost) = (Some(Default::default()), true);
    }
    copied_picture(&mut f, None);
    f.keys("cmd-v");
    f.sees("Label", "Adding a picture…");
    f.click("row-plans");
    f.kept.lock().unwrap().slow = None;
    f.is_told("A picture wasn’t added to House rules.");
}

#[gpui::test]
fn a_live_pages_header_fits_in_every_window(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let people: Vec<UserDto> = (0..8).map(|n| person(&format!("P{n}"))).collect();
    f.knows(&people.iter().collect::<Vec<_>>());
    f.are_there(people.iter().map(|p| is_there(p, false)).collect());
    // The longest that's said with others there, and then without a connection.
    f.kept.lock().unwrap().slow = Some(Default::default());
    copied_picture(&mut f, None);
    f.keys("cmd-v");
    f.sees("Label", "Adding a picture…");
    for is_offline in [false, true] {
        if is_offline {
            f.client().pretend_docs_disconnected();
        }
        for wide in (560..=1400).step_by(20) {
            let wide = gpui::px(wide as f32);
            f.o.cx.simulate_resize(gpui::size(wide, gpui::px(600.)));
            f.o.cx.run_until_parked();
            let mut high = Vec::new();
            for button in ["docs-preview", "docs-more"] {
                let at = f.o.cx.debug_bounds(button).expect(button);
                assert!(
                    at.right() <= wide,
                    "{button} ends at {:?} of {wide}",
                    at.right()
                );
                high.push(at.size.height);
            }
            assert_eq!(high[0], high[1], "in one line, {wide} wide");
        }
    }
}

/// Everything that can be pressed is reached by key.
#[gpui::test]
fn a_page_you_type_in_together_can_be_walked(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.can_be_walked("the page");
}
