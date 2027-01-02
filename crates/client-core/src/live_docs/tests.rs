//! A page and what's written on it, against a server made of a few lines: whatever comes late,
//! twice or in the wrong order, everyone ends with the same text.
#![allow(clippy::unwrap_used)]

use fastrand::Rng;
use tokio::time::Instant;
use yapp_domain::{
    DocCommentId, DocEdit, DocEditId, DocId, MAX_DOC_CHARS, Stays, UserId, WorkspaceId,
};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::docs_comments::{DocCommentsResponse, DocThreadDto, DocWords};
use yapp_protocol::docs_live::{
    DocCursorDto, DocCursors, DocEditedDto, DocEditsResponse, DocPeople, DocSelection,
    OpenDocResponse,
};
use yapp_protocol::http::ErrorCode;

use super::page::Page;
use super::{Going, Step, WhyCopied};
use crate::api::ApiError;
use crate::cache::docs::UnsentDoc;

const VIEW: u64 = 7;

/// Orders edits as the server does.
struct Server {
    text: String,
    edits: Vec<DocEditedDto>,
}

impl Server {
    fn new(text: &str) -> Server {
        Server {
            text: text.into(),
            edits: Vec::new(),
        }
    }

    fn after(&self, number: u64) -> Vec<DocEditedDto> {
        self.edits[number as usize..].to_vec()
    }

    fn take(&mut self, id: DocEditId, on: u64, edit: DocEdit) -> Vec<DocEditedDto> {
        if !self.edits.iter().any(|known| known.id == id) {
            let since = self.after(on);
            let edit = (since.iter()).fold(edit, |edit, e| edit.moved_past(&e.edit));
            self.text = edit.apply_to_doc(&self.text).unwrap();
            self.edits.push(DocEditedDto {
                number: self.edits.len() as u64 + 1,
                id,
                user_id: Some(UserId::new()),
                edit,
            });
        }
        self.after(on)
    }
}

/// Someone who looks at a page, with an editor of their own that lags behind.
struct Writer {
    page: Page,
    shows: String,
}

impl Writer {
    fn new(server: &Server) -> Writer {
        let mut page = Page::default();
        page.start_anew(server.edits.len() as u64, server.text.clone());
        let shows = page.show(VIEW);
        Writer { page, shows }
    }

    fn write(&mut self, edit: &DocEdit) {
        self.page.write(VIEW, edit).unwrap();
        self.shows = edit.apply(&self.shows).unwrap();
    }

    fn take(&mut self) {
        let theirs = self.page.take(VIEW);
        self.shows = theirs.apply(&self.shows).unwrap();
    }

    fn send(&mut self, server: &mut Server) -> Option<Vec<DocEditedDto>> {
        let on = self.page.number();
        let (sent, _) = self.page.next_to_send()?;
        Some(server.take(sent.id, on, sent.edit))
    }
}

fn some_edit(rng: &mut Rng, text: &str) -> DocEdit {
    let len = text.chars().count();
    let at = rng.usize(0..=len);
    let removed = rng.usize(0..=(len - at).min(4));
    let added: String = (0..rng.usize(0..4))
        .map(|_| *rng.choice(&['a', 'b', '\n', 'é', ' ']).unwrap())
        .collect();
    DocEdit::replacing(at, removed, added)
}

#[test]
fn everyone_ends_with_the_same_text_whatever_gets_lost() {
    for seed in 0..300 {
        let mut rng = Rng::with_seed(seed);
        let mut server = Server::new("One line\nand another");
        let mut writers: Vec<Writer> = (0..3).map(|_| Writer::new(&server)).collect();
        for _ in 0..80 {
            let writer = &mut writers[rng.usize(0..3)];
            match rng.u8(0..10) {
                0..=3 => {
                    let edit = some_edit(&mut rng, &writer.shows);
                    writer.write(&edit);
                }
                4 => writer.take(),
                5 | 6 => {
                    let answer = writer.send(&mut server);
                    // One in three answers is lost, and the edit sent again some time.
                    if let Some(answer) = answer.filter(|_| rng.u8(0..3) > 0) {
                        writer.page.hear(answer).unwrap();
                    }
                }
                7 => {
                    // Some frames, in no order.
                    let mut some = server.edits.clone();
                    rng.shuffle(&mut some);
                    some.truncate(rng.usize(0..6));
                    writer.page.hear(some).unwrap();
                }
                8 => {
                    // The app stops and starts again.
                    if let Some(unsent) = writer.page.unsent() {
                        let stored = serde_json::to_string(&unsent).unwrap();
                        let stored = serde_json::from_str(&stored).unwrap();
                        writer.take();
                        writer.page = Page::kept(stored).unwrap();
                        assert_eq!(writer.page.show(VIEW), writer.shows, "seed {seed}");
                    }
                }
                _ => {
                    let missed = server.after(writer.page.number());
                    writer.page.hear(missed).unwrap();
                }
            }
        }
        for writer in &mut writers {
            while let Some(answer) = writer.send(&mut server) {
                writer.page.hear(answer).unwrap();
            }
        }
        for writer in &mut writers {
            let missed = server.after(writer.page.number());
            writer.page.hear(missed).unwrap();
            writer.take();
            assert_eq!(writer.page.text(), server.text, "seed {seed}");
            assert_eq!(writer.shows, server.text, "seed {seed}");
            assert!(!writer.page.has_unsent() && !writer.page.is_behind());
        }
    }
}

#[test]
fn what_cant_be_joined_is_given_back_whole() {
    let server = Server::new("abc");
    let mut writer = Writer::new(&server);
    writer.write(&DocEdit::replacing(3, 0, "d"));
    let had = writer.page.start_anew(9, "new".into());
    assert_eq!(had.as_deref(), Some("abcd"));
    writer.take();
    assert_eq!(writer.shows, "new");
    assert_eq!(
        writer.page.start_anew(9, "new".into()),
        None,
        "nothing unsent"
    );
}

#[test]
fn two_views_of_one_page_show_the_same() {
    let server = Server::new("abc");
    let mut writer = Writer::new(&server);
    writer.page.add_view(8);
    writer.write(&DocEdit::replacing(0, 0, "x"));
    let other = writer.page.take(8).apply("").unwrap();
    assert_eq!(other, "xabc");
    writer
        .page
        .write(8, &DocEdit::replacing(4, 0, "y"))
        .unwrap();
    writer.take();
    assert_eq!(writer.shows, "xabcy");
}

#[test]
fn a_cursor_told_early_or_late_stands_where_it_was_meant() {
    let mut server = Server::new("abc");
    let mut writer = Writer::new(&server);
    let (user_id, at) = (UserId::new(), |place| DocSelection {
        from: place,
        to: place,
    });
    let told = |number, place, gone| DocCursors {
        doc_id: yapp_domain::DocId::new(),
        number,
        cursors: vec![DocCursorDto {
            device: 1,
            user_id,
            at: at(place),
        }],
        gone,
    };
    let shown = |writer: &Writer| -> Vec<_> {
        let cursors = writer.page.cursors().into_iter();
        cursors.map(|cursor| cursor.at.to).collect()
    };
    server.take(DocEditId::new(), 0, DocEdit::replacing(0, 0, "xx"));
    // Of a text that isn't here yet.
    writer.page.hear_cursors(told(1, 3, vec![]));
    assert_eq!(shown(&writer), [0_usize; 0]);
    assert!(writer.page.is_behind());
    writer.page.hear(server.after(0)).unwrap();
    assert_eq!(shown(&writer), [3]);
    // Of one that's older than what's here.
    writer.page.hear_cursors(told(0, 2, vec![]));
    assert_eq!(shown(&writer), [4]);
    // What's written here moves it as well.
    writer.take();
    writer.write(&DocEdit::replacing(0, 1, ""));
    assert_eq!(shown(&writer), [3]);
    let gone = DocCursors {
        cursors: vec![],
        ..told(1, 0, vec![1])
    };
    writer.page.hear_cursors(gone);
    assert_eq!(shown(&writer), [0_usize; 0]);
}

#[test]
fn your_cursor_goes_with_the_edit_or_on_its_own() {
    let mut server = Server::new("abc");
    let mut writer = Writer::new(&server);
    let at = |place| DocSelection {
        from: place,
        to: place,
    };
    writer.page.point(VIEW, at(1));
    assert_eq!(writer.page.cursor_to_tell(), Some(at(1)));
    writer.page.told_cursor();
    assert_eq!(writer.page.cursor_to_tell(), None);
    writer.write(&DocEdit::replacing(1, 0, "x"));
    let (_, cursor) = writer.page.next_to_send().unwrap();
    assert_eq!(cursor, Some(at(2)), "behind what was typed");
    let answer = writer.send(&mut server).unwrap();
    writer.page.hear(answer).unwrap();
    assert_eq!(writer.page.cursor_to_tell(), None);
    assert_eq!(
        at(2).moved_past(&DocEdit::replacing(2, 0, "y"), Stays::Before),
        at(2)
    );
}

/// A page that says "abc", with "d" written after it.
fn with_something_unsent() -> Going {
    let mut going = Going::new(true);
    going.page.start_anew(1, "abc".into());
    going.page.show(VIEW);
    let edit = DocEdit::replacing(3, 0, "d");
    going.page.write(VIEW, &edit).unwrap();
    going.page.next_to_send().unwrap();
    going
}

#[test]
fn only_a_refusal_of_the_edit_itself_makes_a_copy() {
    let refused = |status, code| ApiError::Status {
        status,
        code,
        message: String::new(),
        retry_after_s: None,
        limit: None,
        user_id: None,
    };
    let passing = [
        (401, ErrorCode::Unauthorized),
        (404, ErrorCode::UnknownEndpoint),
        (408, ErrorCode::Unknown),
        (421, ErrorCode::Unknown),
        (425, ErrorCode::Unknown),
        (429, ErrorCode::Unknown),
        (429, ErrorCode::RateLimited),
        (502, ErrorCode::Unknown),
        (503, ErrorCode::Unavailable),
    ];
    for (status, code) in passing {
        let mut going = with_something_unsent();
        let id = going.page.next_to_send().unwrap().0.id;
        going.heard_back(true, Err(refused(status, code)));
        assert!(going.new_copies.is_empty(), "{status} {code:?}");
        assert_eq!(going.page.text(), "abcd", "{status} {code:?}");
        assert!(going.next.is_some(), "{status} {code:?}: sent again later");
        let again = going.page.next_to_send().unwrap().0.id;
        assert_eq!(again, id, "{status} {code:?}: as the same edit");
    }
    let about_it = [
        (400, ErrorCode::InvalidRequest),
        (413, ErrorCode::PayloadTooLarge),
    ];
    for (status, code) in about_it {
        let mut going = with_something_unsent();
        // Not when it's the answer to which edits were missed.
        going.heard_back(false, Err(refused(status, code)));
        assert_eq!(going.page.text(), "abcd", "{status} {code:?}");
        going.heard_back(true, Err(refused(status, code)));
        assert_eq!(going.page.text(), "abc", "{status} {code:?}");
        let copy = &going.new_copies[0];
        assert_eq!((copy.text.as_str(), copy.why), ("abcd", WhyCopied::Refused));
    }
}

#[test]
fn a_kept_edit_over_the_limits_of_one_thats_sent_is_read_back() {
    // Others can have made it longer than a page may be, by the time this is put on top.
    let long = "a".repeat(MAX_DOC_CHARS + 10);
    for is_sent in [false, true] {
        let mut page = Page::default();
        page.start_anew(1, long.clone());
        page.show(VIEW);
        let edit =
            DocEdit::replacing(0, 1, "x").then(&DocEdit::replacing(MAX_DOC_CHARS - 5, 15, "end"));
        page.write(VIEW, &edit).unwrap();
        if is_sent {
            page.next_to_send().unwrap();
        }
        let stored = serde_json::to_string(&page.unsent().unwrap()).unwrap();
        let kept = Page::kept(serde_json::from_str(&stored).unwrap()).unwrap();
        assert!(kept.text() == page.text(), "sent: {is_sent}");
        assert_eq!(kept.unsent(), page.unsent(), "sent: {is_sent}");
    }
}

#[test]
fn whats_kept_and_cant_be_read_becomes_a_copy_of_its_words() {
    let doc = about();
    let title = serde_json::to_string(&doc).unwrap();
    // The number is missing; the edit is outside the text; not JSON; and a doc that isn't one.
    let id = DocEditId::new();
    let sent = format!(r#"{{"id":"{id}","edit":[{{"at":3,"text":"d"}}]}}"#);
    let cases = [
        (
            title.as_str(),
            format!(r#"{{"theirs":"abc","sent":{sent},"waiting":[[{{"at":4,"text":"e"}}]]}}"#),
            "abc\nd\ne",
        ),
        (
            &title,
            r#"{"number":1,"theirs":"abc","sent":null,"waiting":[[{"at":9,"text":"e"}]]}"#.into(),
            "abc\ne",
        ),
        (&title, "what's this".into(), "what's this"),
        (
            r#"{"title":"Plan"}"#,
            r#"{"number":1,"theirs":"abc","sent":null,"waiting":[[{"at":3,"text":"d"}]]}"#.into(),
            "abc\nd",
        ),
    ];
    for (doc, unsent, words) in cases {
        let kept = UnsentDoc {
            id: DocId::new(),
            doc: doc.into(),
            unsent: unsent.clone(),
        };
        let mut going = Going::kept(&kept, true);
        let Step::Copy(copy) = going.step(Instant::now()) else {
            panic!("{unsent}: the copy is first");
        };
        assert_eq!(copy.text, words, "{unsent}");
        assert_eq!(copy.title, "Plan", "{unsent}");
        assert_eq!(copy.why, WhyCopied::Unreadable, "{unsent}");
    }
}

pub(super) fn about() -> DocSummaryDto {
    DocSummaryDto {
        id: DocId::new(),
        workspace_id: WorkspaceId::new(),
        kind: yapp_domain::DocKind::default(),
        parent: None,
        closed: false,
        may_change: Some(true),
        may_delete: None,
        title: "Plan".into(),
        version: 1,
        changed_by: None,
        changed_at: time::OffsetDateTime::UNIX_EPOCH,
        authors: Vec::new(),
        more_authors: 0,
    }
}

/// The server was set back to the text after the edit `number`: it never had the later ones.
fn set_back(number: u64) -> OpenDocResponse {
    OpenDocResponse {
        doc: about(),
        number,
        text: Some("older".into()),
        edits: Vec::new(),
        device: 1,
        people: DocPeople::default(),
        cursors: Vec::new(),
    }
}

fn typed(number: u64) -> DocEditedDto {
    DocEditedDto {
        number,
        id: DocEditId::new(),
        user_id: None,
        edit: DocEdit::replacing(0, 0, "x"),
    }
}

#[test]
fn a_server_set_back_to_an_older_text_isnt_asked_for_what_it_never_had() {
    let mut going = with_something_unsent();
    going.page.give_up();
    going.doc = Some(about());
    going.opened = true;
    // One is held until the one before it comes.
    going.page.hear(vec![typed(2), typed(3), typed(6)]).unwrap();
    assert!(matches!(going.step(Instant::now()), Step::Missed(3)));
    going.cut_off();
    assert!(matches!(going.step(Instant::now()), Step::Open(_)));
    going.was_opened(going.turn, Ok(set_back(1)));
    // Only what's said about the page.
    assert!(matches!(going.step(Instant::now()), Step::Threads));
    // And the page is kept for when there's no connection.
    assert!(matches!(going.step(Instant::now()), Step::KeepPage(..)));
    let next = going.step(Instant::now());
    assert!(matches!(next, Step::Wait(_)), "nothing is missing");
    // Those that others write from here on are taken, and none from before.
    for number in 2..=6 {
        going.page.hear(vec![typed(number)]).unwrap();
        assert_eq!(going.page.number(), number);
    }
    assert_eq!(going.page.text(), "xxxxxolder");
}

#[test]
fn what_the_server_told_while_a_page_was_opened_is_still_asked_for() {
    let mut going = with_something_unsent();
    going.page.give_up();
    going.doc = Some(about());
    assert!(matches!(going.step(Instant::now()), Step::Open(_)));
    // One that was too long for a frame, right after the answer was made.
    going.page.goes_to(2);
    going.was_opened(going.turn, Ok(set_back(1)));
    assert!(matches!(going.step(Instant::now()), Step::Missed(1)));
}

#[test]
fn a_server_that_says_there_is_nothing_more_isnt_asked_again() {
    let mut going = with_something_unsent();
    going.page.give_up();
    going.doc = Some(about());
    going.opened = true;
    going.page.goes_to(9);
    assert!(matches!(going.step(Instant::now()), Step::Missed(1)));
    going.heard_back(false, Ok(DocEditsResponse { edits: Vec::new() }));
    assert!(matches!(going.step(Instant::now()), Step::Wait(_)));
}

#[test]
fn words_are_found_again_past_everything_written_since() {
    let mut server = Server::new("Bring bread");
    let mut alice = Writer::new(&server);
    alice.write(&DocEdit::replacing(11, 0, " and jam"));
    // Bob's edit is here, and not on Alice's screen yet when she chooses "jam".
    let bobs = DocEdit::replacing(0, 0, "Do ");
    let theirs = server.take(DocEditId::new(), 0, bobs);
    alice.page.hear(theirs).unwrap();
    let chosen = DocSelection { from: 16, to: 19 };
    alice.page.mark(1, VIEW, chosen);
    let answer = alice.send(&mut server).unwrap();
    alice.page.hear(answer).unwrap();
    alice.take();
    assert_eq!(alice.shows, "Do Bring bread and jam");
    let about = alice.page.marked(1).unwrap();
    let there = DocWords {
        on: 2,
        from: 19,
        to: 22,
    };
    assert_eq!(about, there);
    alice.write(&DocEdit::replacing(18, 4, ""));
    assert_eq!(alice.page.marked(1), None, "they're gone");

    // What was said about "bread" after the first edit, heard after the second.
    let thread = DocThreadDto {
        id: DocCommentId::new(),
        at: Some(DocSelection { from: 9, to: 14 }),
        words: "bread".into(),
        done_at: None,
        done_by: None,
        comments: Vec::new(),
    };
    let said = |number| DocCommentsResponse {
        number,
        threads: vec![thread.clone()],
    };
    alice.write(&DocEdit::replacing(0, 3, ""));
    assert!(alice.page.set_threads(said(1)));
    let at = |page: &Page| page.threads()[0].at.map(|at| (at.from, at.to));
    assert_eq!(at(&alice.page), Some((6, 11)));
    assert!(
        !alice.page.set_threads(said(3)),
        "of a text that isn't here yet"
    );
    alice.write(&DocEdit::replacing(5, 6, ""));
    assert_eq!(at(&alice.page), None);
}

#[test]
fn whats_written_goes_before_whats_said_about_the_page() {
    let mut going = with_something_unsent();
    let now = Instant::now();
    (going.opened, going.disk_fails) = (true, true);
    going.threads_due = Some(now);
    assert!(matches!(going.step(now), Step::Send(_)));
    // Until the next edit may go there's time to ask.
    assert!(matches!(going.step(now), Step::Threads));
    going.threads_due = Some(now + super::THREADS_AGAIN);
    let later = now + going.beat;
    assert!(
        matches!(going.step(later), Step::Send(_)),
        "whatever became of that"
    );
}

#[test]
fn a_page_knows_who_wrote_in_it_last_since_it_was_opened() {
    let mut going = Going::new(true);
    going.was_opened(0, Ok(set_back(3)));
    assert_eq!(going.now().wrote, None, "what's said of the doc says it");
    let (first, last) = (typed(4), typed(5));
    going.hear(vec![first.clone(), last.clone()]).unwrap();
    assert_eq!(going.now().wrote.map(|w| w.by), Some(last.user_id));
    // Told twice.
    going.hear(vec![first]).unwrap();
    assert_eq!(going.now().wrote.map(|w| w.by), Some(last.user_id));
    going.was_opened(0, Ok(set_back(5)));
    assert_eq!(going.now().wrote, None);
}
