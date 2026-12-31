//! Two editors of one page, and someone elsewhere who writes in it too: whatever they do, in
//! whatever order they hear of it, the text is the same in the end and nothing is lost.
#![allow(clippy::unwrap_used)]

use gpui::{Entity, EntityInputHandler as _, TestAppContext, VisualTestContext};
use yapp_domain::DocEditId;
use yapp_protocol::docs_live::{DocEdited, DocEditedDto, DocPeople, OpenDocResponse};
use yapp_protocol::gateway::ServerFrame;

use super::*;
use crate::form::testing::offline_client;

struct Two {
    a: Entity<Together>,
    b: Entity<Together>,
}

impl Render for Two {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.a.clone())
            .child(self.b.clone())
    }
}

struct Shared<'a> {
    a: Entity<Together>,
    b: Entity<Together>,
    client: ClientHandle,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
    doc: DocId,
    /// What the server has, and the number of its newest edit.
    theirs: String,
    number: u64,
    cx: &'a mut VisualTestContext,
}

/// Any numbers, the same in every run (xorshift64).
struct Any(u64);

impl Any {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % most.max(1) as u64) as usize
    }

    fn one_of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

fn answer(doc: DocId, may_change: bool, text: &str) -> OpenDocResponse {
    let mut about = crate::docs::tree::tests::doc(1, None);
    (about.id, about.may_change) = (doc, Some(may_change));
    OpenDocResponse {
        doc: about,
        number: 0,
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

fn open<'a>(cx: &'a mut TestAppContext, text: &str) -> Shared<'a> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client();
    let jobs = crate::job::Jobs::on(rt.handle());
    let doc = DocId::new();
    let handle = client.clone();
    let (two, cx) = cx.add_window_view(move |_, cx| {
        let mut one = || cx.new(|cx| Together::open(&jobs, &handle, doc, Theme::load(true), cx));
        Two { a: one(), b: one() }
    });
    client.pretend_doc_opened(doc, answer(doc, true, text));
    let (a, b) = two.read_with(cx, |two, _| (two.a.clone(), two.b.clone()));
    let mut shared = Shared {
        a,
        b,
        client,
        rt,
        _dir: dir,
        doc,
        theirs: text.to_owned(),
        number: 0,
        cx,
    };
    shared.follow(0);
    shared.follow(1);
    shared
}

impl Shared<'_> {
    fn page(&self, which: usize) -> Entity<Together> {
        [&self.a, &self.b][which].clone()
    }

    fn editor(&self, which: usize) -> Entity<TextEditor> {
        let page = self.page(which);
        page.read_with(self.cx, |p, _| p.editor.clone().unwrap())
    }

    fn text(&self, which: usize) -> String {
        self.editor(which).read_with(self.cx, |e, _| e.text())
    }

    fn follow(&mut self, which: usize) {
        self.page(which).update(self.cx, |p, cx| p.follow(cx));
        self.cx.run_until_parked();
    }

    /// Someone elsewhere writes `edit` in what the server has.
    fn elsewhere(&mut self, edit: DocEdit) {
        self.theirs = edit.apply(&self.theirs).unwrap();
        self.number += 1;
        let frame = ServerFrame::DocEdited(DocEdited {
            doc_id: self.doc,
            number: self.number,
            edits: vec![DocEditedDto {
                number: self.number,
                id: DocEditId::new(),
                user_id: None,
                edit,
            }],
        });
        self.rt.block_on(self.client.pretend_server_says(frame));
    }

    fn types(&mut self, which: usize, text: &str) {
        self.editor(which).update_in(self.cx, |e, window, cx| {
            e.replace_text_in_range(None, text, window, cx)
        });
        self.cx.run_until_parked();
    }

    fn composes(&mut self, which: usize, text: &str) {
        self.editor(which).update_in(self.cx, |e, window, cx| {
            e.replace_and_mark_text_in_range(None, text, None, window, cx)
        });
        self.cx.run_until_parked();
    }

    fn keys(&mut self, which: usize, keys: &str) {
        let editor = self.editor(which);
        self.cx
            .update(|window, cx| window.focus(&editor.focus_handle(cx), cx));
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    /// Both hear of everything, and show the same as the page has.
    fn agree(&mut self, when: &str) {
        self.follow(0);
        self.follow(1);
        let _in = self.rt.enter();
        let right = self.client.open_doc(self.doc).text();
        assert_eq!(self.text(0), right, "the first, {when}");
        assert_eq!(self.text(1), right, "the second, {when}");
    }
}

#[gpui::test]
fn letters_go_from_one_editor_into_the_other(cx: &mut TestAppContext) {
    let mut s = open(cx, "Bring bread");
    s.types(0, "👩‍👩‍👦 ");
    s.keys(1, "end");
    s.types(1, " and é");
    assert_eq!(s.text(0), "👩‍👩‍👦 Bring bread", "not told yet");
    s.agree("after both wrote");
    assert_eq!(s.text(0), "👩‍👩‍👦 Bring bread and é");
    s.types(0, "Please ");
    s.elsewhere(DocEdit::replacing(6, 5, "🥖"));
    s.agree("with one from elsewhere");
    assert_eq!(s.text(1), "👩‍👩‍👦 Please Bring 🥖 and é");
}

#[gpui::test]
fn undo_takes_back_only_your_own_and_after_others_wrote_too(cx: &mut TestAppContext) {
    let mut s = open(cx, "one two");
    s.keys(0, "end");
    s.types(0, "!");
    s.keys(1, "home");
    s.types(1, "zero ");
    s.elsewhere(DocEdit::replacing(3, 1, "\n"));
    s.agree("before");
    assert_eq!(s.text(0), "zero one\ntwo!");
    s.keys(0, "secondary-z");
    s.agree("after one's undo");
    assert_eq!(s.text(1), "zero one\ntwo");
    s.keys(0, "secondary-z secondary-z");
    s.agree("nothing more of theirs");
    assert_eq!(s.text(1), "zero one\ntwo");
    s.keys(1, "secondary-z");
    s.keys(0, "secondary-shift-z");
    s.agree("after the other's");
    assert_eq!(s.text(0), "one\ntwo!");
}

#[gpui::test]
fn what_replaces_a_selection_meets_what_came_into_it(cx: &mut TestAppContext) {
    let mut s = open(cx, "keep this word here");
    s.keys(0, "home");
    for _ in 0..5 {
        s.keys(0, "right");
    }
    for _ in 0..9 {
        s.keys(0, "shift-right");
    }
    // Selected is "this word". Someone writes in it, and this editor hasn't heard.
    s.elsewhere(DocEdit::replacing(10, 0, "new "));
    s.types(0, "that");
    s.agree("after");
    assert_eq!(
        s.text(0),
        "keep thatnew  here",
        "what someone else wrote stays"
    );
}

#[gpui::test]
fn everyone_ends_with_the_same_text_whatever_they_do(cx: &mut TestAppContext) {
    let mut s = open(cx, "# Räume\n\n- one 👍🏽\n- two");
    let words = ["a", "é", "👩‍💻", "\n", "word ", "漢字", "- "];
    let keys = [
        "backspace",
        "delete",
        "left",
        "shift-left",
        "shift-right shift-right",
        "up",
        "end",
        "enter",
        "secondary-z",
        "secondary-shift-z",
        "secondary-b",
    ];
    for seed in 0..12 {
        let mut rng = Any(seed + 1);
        for round in 0..120 {
            let who = rng.below(2);
            match rng.below(12) {
                0..=3 => s.types(who, rng.one_of(&words)),
                4 | 5 => s.keys(who, rng.one_of(&keys)),
                6 => s.composes(who, "か"),
                7 | 8 => {
                    let long = s.theirs.chars().count();
                    let at = rng.below(long + 1);
                    let gone = rng.below((long - at).min(3) + 1);
                    let text = rng.one_of(&words);
                    s.elsewhere(DocEdit::replacing(at, gone, text));
                }
                _ => s.follow(who),
            }
            if round % 40 == 39 {
                s.agree(&format!("seed {seed}, round {round}"));
            }
        }
    }
}

#[gpui::test]
fn nothing_that_was_written_is_gone_or_there_twice(cx: &mut TestAppContext) {
    let mut s = open(cx, "");
    let mut rng = Any(7);
    let mut written: Vec<char> = Vec::new();
    // Letters that are there once each.
    for letter in (0x4E00..0x4E00 + 400).filter_map(char::from_u32) {
        written.push(letter);
        let who = rng.below(3);
        if who == 2 {
            let at = rng.below(s.theirs.chars().count() + 1);
            s.elsewhere(DocEdit::replacing(at, 0, letter));
        } else {
            if rng.below(2) == 0 {
                s.keys(who, rng.one_of(&["left", "right", "up", "home", "end"]));
            }
            match rng.below(2) == 0 {
                true => s.types(who, &letter.to_string()),
                false => {
                    s.composes(who, "?");
                    s.types(who, &letter.to_string());
                }
            }
        }
        if rng.below(4) == 0 {
            s.follow(rng.below(2));
        }
    }
    s.agree("in the end");
    let mut is_there: Vec<char> = s.text(0).chars().collect();
    is_there.sort_unstable();
    assert_eq!(is_there, written);
}

#[gpui::test]
fn a_page_thats_full_says_so_and_stays_as_it_is(cx: &mut TestAppContext) {
    let full = "x".repeat(MAX_DOC_CHARS);
    let mut s = open(cx, &full);
    s.types(0, "y");
    assert!(s.text(0) == full);
    let why = s.a.read_with(s.cx, |p, _| p.went_wrong().cloned());
    let says = "That doesn’t fit: a page is at most 50,000 characters.";
    assert_eq!(why.as_deref(), Some(says));
    s.keys(0, "delete");
    let why = s.a.read_with(s.cx, |p, _| p.went_wrong().cloned());
    assert_eq!(why, None, "it's over once something goes in");
    s.agree("after");
}

#[gpui::test]
fn what_other_programs_copy_goes_in_the_same_here_and_there(cx: &mut TestAppContext) {
    let pasted = [
        // A spreadsheet's cells.
        ("Boss\tTries\r\nZul\t12\r\n", "Boss    Tries\nZul    12\n"),
        // A file's first bytes, a web page's soft hyphen, and which way it reads.
        ("\u{feff}Raid\u{ad}ers\u{200f}\u{200b}!", "Raiders!"),
        // Word's own line break.
        ("one\u{b}two", "one\ntwo"),
        // The joiners in these are theirs.
        (
            "👩\u{200d}💻 🏴󠁧󠁢󠁳󠁣󠁴󠁿 می\u{200c}خواهم",
            "👩\u{200d}💻 🏴󠁧󠁢󠁳󠁣󠁴󠁿 می\u{200c}خواهم",
        ),
    ];
    for (copied, there) in pasted {
        let mut s = open(cx, "ab");
        s.keys(0, "home right");
        s.cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.into()));
        s.keys(0, "secondary-v");
        s.types(0, ".");
        s.agree("after pasting");
        assert_eq!(s.text(1), format!("a{there}.b"));
    }
}

#[gpui::test]
fn a_phrase_being_composed_stays_when_the_text_gives_way_to_how_it_reads(cx: &mut TestAppContext) {
    let mut s = open(cx, "one ");
    s.keys(0, "end");
    s.composes(0, "にほ");
    s.a.update(s.cx, |p, cx| p.toggle_preview(cx));
    s.a.update(s.cx, |p, cx| p.toggle_preview(cx));
    s.types(0, "x");
    assert_eq!(s.text(0), "one にほx");
    // You may only read it, and then write again.
    s.composes(0, "んご");
    for may_change in [false, true] {
        let answer = answer(s.doc, may_change, "one にほxんご");
        s.client.pretend_doc_opened(s.doc, answer);
        s.follow(0);
    }
    s.types(0, "y");
    s.agree("in the end");
    assert_eq!(s.text(0).matches("んご").count(), 1, "{}", s.text(0));
    assert!(s.text(0).contains('y'));
}

/// It stays open for reading while it grows, and it's one press to write in it.
#[gpui::test]
fn a_page_that_an_agent_wrote_opens_for_reading(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let who = |bot| UserDto {
        bot,
        ..crate::shell_fixture::person("atlas")
    };
    for (by, authors, more, reads) in [
        (Some(who(true)), vec![], 0, true),
        (Some(who(true)), vec![who(true), who(true)], 0, true),
        (Some(who(false)), vec![], 0, false),
        // A person wrote in it too.
        (Some(who(true)), vec![who(true), who(false)], 0, false),
        (Some(who(true)), vec![who(true)], 1, false),
        (None, vec![], 0, false),
    ] {
        let (rt, client, _dir) = offline_client();
        let jobs = crate::job::Jobs::on(rt.handle());
        let doc = DocId::new();
        let page = cx.new(|cx| Together::open(&jobs, &client, doc, Theme::load(true), cx));
        let answered = |text: &str| {
            let mut answer = answer(doc, true, text);
            answer.doc.changed_by = by.clone();
            answer.doc.authors = authors.clone();
            answer.doc.more_authors = more;
            answer
        };
        for text in ["## Steps", "## Steps\n- [x] One"] {
            client.pretend_doc_opened(doc, answered(text));
            page.update(cx, |page, cx| page.follow(cx));
            assert_eq!(page.read_with(cx, |page, _| page.reads()), reads);
        }
        page.update(cx, |page, cx| {
            page.toggle_preview(cx);
            page.follow(cx);
            assert_eq!(page.reads(), !reads, "as you chose");
        });
    }
}
