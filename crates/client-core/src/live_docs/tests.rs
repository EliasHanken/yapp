//! A page and what's written on it, against a server made of a few lines: whatever comes late,
//! twice or in the wrong order, everyone ends with the same text.
#![allow(clippy::unwrap_used)]

use fastrand::Rng;
use yapp_domain::{DocEdit, DocEditId, Stays, UserId};
use yapp_protocol::docs_live::{DocCursorDto, DocCursors, DocEditedDto, DocSelection};

use super::page::Page;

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
