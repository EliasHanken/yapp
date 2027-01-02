//! Typing together in a doc (`docs.live.v1`, docs/plans/2026-12-27-docs.md, slice 13): a page is
//! open for as long as what [`ClientHandle::open_doc`] gives is held.
//!
//! - **Writing never waits.** [`LiveDoc::write`] changes the text here at once; one edit at a time
//!   goes to the server, and what's written meanwhile goes with the next. What others wrote comes
//!   out of [`LiveDoc::take`], moved past what's written here ([`page`]).
//! - **Nothing written is lost.** Without a connection it waits, on disk too, and goes to the
//!   server once there is one, whether or not the page is open here by then. What can't be
//!   joined any more is kept as "Your copy" ([`ClientHandle::doc_copies`]).
//! - **Nothing is written twice.** An edit is on disk with its id before it's sent, so after an
//!   answer that got lost, or an app that ended before it came, it's sent again with that id, and
//!   the server does it once.
//! - **A page opened lately can be read** without a connection, as the server had it ([`kept`]).
//! - Others' cursors, and who has the page open, are in memory only.
//! - Texts are never logged.

pub(crate) mod comments;
pub(crate) mod kept;
mod lists;
mod page;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::Method;
use time::OffsetDateTime;
use tokio::sync::Notify;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;
use yapp_domain::{DocEdit, DocEditError, DocEditId, DocId, UserId};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::docs_live::{
    DocCursorDto, DocCursorRequest, DocCursors, DocEdited, DocEditedDto, DocEditsResponse,
    DocPeopleChanged, DocPersonDto, DocSelection, EditDocRequest, OpenDocRequest, OpenDocResponse,
};
use yapp_protocol::http::ErrorCode;

use self::kept::Keeping;
pub use self::lists::{DocsOpenNow, OpenBy, WatchingDocs};
pub(crate) use self::page::Unsent;
use self::page::{Page, Sent};
use crate::api::{ApiError, transport};
use crate::cache::doc_pages::KeptPage;
use crate::cache::docs::UnsentDoc;
use crate::client::{ClientEvent, ClientHandle};
use crate::docs::DocSaved;
use crate::engine::{Shared, now_ms};
use crate::error::{ClientError, Result};
use crate::panels::a_moment;

/// Between two edits, until the server says otherwise.
const BEAT: Duration = Duration::from_millis(150);
/// What isn't sent for so long is kept on disk.
const KEEP_AFTER: Duration = Duration::from_millis(500);
/// Between two times a doc is opened, at least.
const APART: Duration = Duration::from_secs(1);
/// Waits after no answer came, doubling up to the longest.
const AGAIN_FIRST: Duration = Duration::from_millis(500);
const AGAIN_LONGEST: Duration = Duration::from_secs(15);

/// How it goes with a page that's open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveState {
    /// Asked for. What's here already may be behind.
    Opening,
    /// Everyone sees what's written as it's written.
    Live,
    /// Not connected, or the server doesn't answer: what you write is kept here.
    Offline,
    /// It isn't there any more, or you don't see it.
    Gone,
}

/// Who wrote in a page last, and when that came here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastWrote {
    /// Missing if their account is gone, or there's a block between you.
    pub by: Option<UserId>,
    pub at: OffsetDateTime,
}

/// A page as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveDocNow {
    /// Goes up with every change.
    pub changes: u64,
    pub state: LiveState,
    /// Its title, and whether you may change it. `None` until it was opened once.
    pub doc: Option<DocSummaryDto>,
    /// It's as this device kept it, and the server had it so then (Unix milliseconds): it can be
    /// read, and written in once the server has answered.
    pub kept_at: Option<i64>,
    /// The last that the server took since it said what's in `doc`; none if nobody wrote.
    pub wrote: Option<LastWrote>,
    /// Who has it open, you too: those who may change it first, and of each kind who came first.
    pub people: Vec<DocPersonDto>,
    /// How many more there are, whom the server only counts.
    pub more_people: u32,
    /// Everyone else's cursors, and yours on your other devices. They stand in the text as it is
    /// once you put in what [`LiveDoc::take`] gives.
    pub cursors: Vec<DocCursorDto>,
    /// Something you wrote isn't on the server yet.
    pub unsent: bool,
    /// Goes up when a copy of yours is made ([`ClientHandle::doc_copies`]).
    pub copies: u64,
    /// Goes up when the text was read anew, and not as others wrote it: undoing in it what you
    /// wrote before could put in twice what's there again.
    pub anew: u64,
}

/// Why a letter isn't taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CantWrite {
    #[error("this page isn't there yet")]
    NotYet,
    #[error("you can read this page, not change it")]
    ReadsOnly,
    #[error("this page isn't there any more")]
    Gone,
    #[error("{0}")]
    Refused(#[from] DocEditError),
}

/// Why what you wrote is kept as a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyCopied {
    /// The server doesn't have the edits any more that others made meanwhile.
    TooLate,
    /// You may only read the page now.
    ReadsOnly,
    /// The page is gone, or you don't see it any more.
    Gone,
    /// The server didn't take it: with what others wrote it's too long, for one.
    Refused,
    /// It was kept here in a way this app can't read. The copy has the words that could be made
    /// out, not always where they stood.
    Unreadable,
}

impl WhyCopied {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            WhyCopied::TooLate => "too_late",
            WhyCopied::ReadsOnly => "reads_only",
            WhyCopied::Gone => "gone",
            WhyCopied::Refused => "refused",
            WhyCopied::Unreadable => "unreadable",
        }
    }

    pub(crate) fn parse(text: &str) -> WhyCopied {
        match text {
            "too_late" => WhyCopied::TooLate,
            "reads_only" => WhyCopied::ReadsOnly,
            "gone" => WhyCopied::Gone,
            "unreadable" => WhyCopied::Unreadable,
            _ => WhyCopied::Refused,
        }
    }
}

/// "Your copy": a page's whole text as you had it, with what couldn't be joined in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocCopy {
    pub id: i64,
    pub doc: DocId,
    pub title: String,
    pub text: String,
    pub why: WhyCopied,
    pub at_ms: i64,
}

/// A page that's open for as long as this is held.
pub struct LiveDoc {
    open: Arc<OpenDoc>,
    shared: Arc<Shared>,
    view: u64,
}

impl std::fmt::Debug for LiveDoc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LiveDoc").field(&self.open.id).finish()
    }
}

impl LiveDoc {
    pub fn id(&self) -> DocId {
        self.open.id
    }

    pub fn now(&self) -> LiveDocNow {
        self.open.lock().now()
    }

    /// [`LiveDocNow::changes`], to see whether there's anything new.
    pub fn changes(&self) -> u64 {
        self.open.lock().changes
    }

    /// The whole text, to show it from the start. [`Self::take`] goes on from here.
    pub fn text(&self) -> String {
        self.open.lock().page.show(self.view)
    }

    /// What others wrote since you last took it, to put into the text you show. Move your cursor
    /// ([`DocSelection::moved_past`]) and what can be undone ([`yapp_domain::move_undo_past`])
    /// along. Take it on every [`ClientEvent::LiveDocChanged`].
    pub fn take(&self) -> DocEdit {
        self.open.lock().page.take(self.view)
    }

    /// You wrote `edit` in the text you show. If it isn't taken nothing changed: take it out of
    /// what you show, or show [`Self::text`] anew.
    pub fn write(&self, edit: &DocEdit) -> std::result::Result<(), CantWrite> {
        if edit.is_empty() {
            return Ok(());
        }
        {
            let mut going = self.open.lock();
            going.may_write()?;
            going.page.write(self.view, edit)?;
            going.wrote();
        }
        self.open.wake.notify_one();
        self.open.changed();
        Ok(())
    }

    /// Your cursor, or what you selected, is at `at` in the text you show.
    pub fn point(&self, at: DocSelection) {
        {
            let mut going = self.open.lock();
            if going.may_write().is_err() {
                return;
            }
            going.page.point(self.view, at);
        }
        self.open.wake.notify_one();
    }
}

impl Drop for LiveDoc {
    fn drop(&mut self) {
        {
            let mut going = self.open.lock();
            going.page.drop_view(self.view);
            going.is_left();
        }
        self.open.wake.notify_one();
    }
}

struct OpenDoc {
    id: DocId,
    going: Mutex<Going>,
    /// There's something to do, sooner than there was.
    wake: Notify,
    events: tokio::sync::broadcast::Sender<ClientEvent>,
}

impl OpenDoc {
    fn lock(&self) -> MutexGuard<'_, Going> {
        self.going.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        let _ = self.events.send(ClientEvent::LiveDocChanged(self.id));
    }
}

/// A copy that's to be written to disk.
#[derive(Clone)]
struct NewCopy {
    title: String,
    text: String,
    why: WhyCopied,
}

struct Going {
    page: Page,
    doc: Option<DocSummaryDto>,
    /// The page on this device's disk.
    keeping: Keeping,
    wrote: Option<LastWrote>,
    people: Vec<DocPersonDto>,
    more_people: u32,
    beat: Duration,
    connected: bool,
    /// The server has this device among those who have it open.
    opened: bool,
    gone: bool,
    /// The server didn't answer the last time.
    trouble: bool,
    /// Goes up when an answer to a question asked before isn't about now any more.
    turn: u64,
    /// Who is here was told while it was being opened, so after what the answer says.
    people_heard: bool,
    /// Whether you may type, if that was told while it was being opened.
    may_change_heard: Option<bool>,
    /// Not before then.
    next: Option<Instant>,
    /// How far the server had said its edits go when it was asked for those missing here.
    asked_up_to: u64,
    /// When the next edit or cursor may go.
    beat_at: Option<Instant>,
    unanswered: u32,
    /// When it was last asked to be opened.
    asked_at: Option<Instant>,
    /// From when on what's said about it is to be asked for, if the server has comments. What's
    /// written goes first, and never waits because this failed.
    threads_due: Option<Instant>,
    changes: u64,
    copies: u64,
    new_copies: Vec<NewCopy>,
    /// Since when what's on disk isn't what it should be.
    unkept: Option<Instant>,
    /// Something of it is on disk.
    on_disk: bool,
    /// The edit that's on disk as sent.
    sent_on_disk: Option<DocEditId>,
    /// Since when the server has everything and something is still on disk.
    all_sent: Option<Instant>,
    /// The last write to disk failed: then nothing waits for the disk before it's sent. Text that
    /// reaches the server is worth more than the promise that it's there only once.
    disk_fails: bool,
    /// What's on disk of it couldn't be read. Nothing is written over it, and the page isn't
    /// opened, before it is.
    unread: bool,
}

/// So long what's written waits for an answer about comments at the most.
const THREADS_WITHIN: Duration = Duration::from_secs(3);
/// When that didn't come, it's asked for again after this.
const THREADS_AGAIN: Duration = Duration::from_secs(10);

/// What's next for a page.
enum Step {
    /// What's on disk of it is still to be read.
    Read,
    /// Nothing until then, or until something happens.
    Wait(Option<Instant>),
    Copy(NewCopy),
    Keep(Option<Box<(DocSummaryDto, Unsent)>>),
    /// Keep the page itself, which was opened since that was done last.
    KeepPage(Box<KeptPage>, bool),
    ForgetPage,
    Open(OpenDocRequest),
    Missed(u64),
    Threads,
    Send(EditDocRequest),
    Point(DocCursorRequest),
    /// Nobody shows it here, and the server has everything.
    Close,
    Done,
}

impl Going {
    fn new(connected: bool) -> Going {
        Going {
            page: Page::default(),
            doc: None,
            keeping: Keeping::default(),
            wrote: None,
            people: Vec::new(),
            more_people: 0,
            beat: BEAT,
            connected,
            opened: false,
            gone: false,
            trouble: false,
            turn: 0,
            people_heard: false,
            may_change_heard: None,
            next: None,
            asked_up_to: 0,
            beat_at: None,
            unanswered: 0,
            asked_at: None,
            threads_due: None,
            changes: 0,
            copies: 0,
            new_copies: Vec::new(),
            unkept: None,
            on_disk: false,
            sent_on_disk: None,
            all_sent: None,
            disk_fails: false,
            unread: false,
        }
    }

    /// A page with something unsent in it, as it's on disk. If that can't be read, a copy is made
    /// of the words in it, and takes its place there.
    fn kept(kept: &UnsentDoc, connected: bool) -> Going {
        let read = || {
            let doc = serde_json::from_str::<DocSummaryDto>(&kept.doc)?;
            Ok::<_, serde_json::Error>((doc, serde_json::from_str::<Unsent>(&kept.unsent)?))
        };
        let read = read().inspect_err(|e| tracing::error!("a kept doc can't be read: {e}"));
        let read = read.ok();
        let Some((doc, page)) = read.and_then(|(doc, unsent)| Some((doc, Page::kept(unsent)?)))
        else {
            let doc: serde_json::Value = serde_json::from_str(&kept.doc).unwrap_or_default();
            return Going {
                new_copies: vec![NewCopy {
                    title: doc["title"].as_str().unwrap_or_default().to_owned(),
                    text: page::words_of(&kept.unsent),
                    why: WhyCopied::Unreadable,
                }],
                on_disk: true,
                ..Going::new(connected)
            };
        };
        Going {
            sent_on_disk: page.unsent().and_then(|unsent| unsent.sent_id()),
            page,
            doc: Some(doc),
            on_disk: true,
            ..Going::new(connected)
        }
    }

    fn now(&self) -> LiveDocNow {
        let state = match () {
            () if self.gone => LiveState::Gone,
            () if self.opened => LiveState::Live,
            () if !self.connected || self.trouble => LiveState::Offline,
            () => LiveState::Opening,
        };
        LiveDocNow {
            changes: self.changes,
            state,
            doc: self.doc.clone(),
            kept_at: self.keeping.shown_from,
            wrote: self.wrote,
            people: self.people.clone(),
            more_people: self.more_people,
            cursors: self.page.cursors(),
            unsent: self.page.has_unsent(),
            copies: self.copies,
            anew: self.page.anew(),
        }
    }

    fn may_write(&self) -> std::result::Result<(), CantWrite> {
        match &self.doc {
            _ if self.gone => Err(CantWrite::Gone),
            _ if !self.is_known() => Err(CantWrite::NotYet),
            Some(doc) if doc.may_change == Some(true) => Ok(()),
            _ => Err(CantWrite::ReadsOnly),
        }
    }

    fn wrote(&mut self) {
        self.changes += 1;
        self.unkept.get_or_insert_with(Instant::now);
    }

    fn step(&mut self, now: Instant) -> Step {
        if self.unread {
            return Step::Read;
        }
        if let Some(copy) = self.new_copies.first() {
            return Step::Copy(copy.clone());
        }
        let mut wait = None;
        let mut not_before = |at: Instant| {
            wait = Some(wait.map_or(at, |other: Instant| other.min(at)));
        };
        if self.page.has_unsent() {
            self.all_sent = None;
            match self.unkept.map(|since| since + KEEP_AFTER) {
                Some(due) if due <= now => return self.keep_all(),
                Some(due) => not_before(due),
                None => {}
            }
        } else {
            self.unkept = None;
            if self.on_disk {
                // Not at once: the next letter comes soon, and what's there does no harm.
                let due = *self.all_sent.get_or_insert(now) + KEEP_AFTER;
                if due <= now || !self.page.has_views() {
                    return self.keep_all();
                }
                not_before(due);
            }
        }
        let is_used = self.page.has_views() || self.page.has_unsent();
        if let Some(due) = self.keeping.forget_at {
            if due <= now {
                return Step::ForgetPage;
            }
            not_before(due);
        }
        // As it's left, or the connection went.
        if self.keeping.due.is_some()
            && (!self.connected || !is_used)
            && let Some((page, is_new)) = self.newest_page()
        {
            return Step::KeepPage(Box::new(page), is_new);
        }
        if !is_used && (!self.opened || !self.connected) {
            return match self.keeping.forget_at {
                // Not before it's gone from the disk.
                Some(_) => Step::Wait(wait),
                None => Step::Done,
            };
        }
        if !self.connected || self.gone {
            return Step::Wait(wait);
        }
        if let Some(next) = self.next.filter(|next| *next > now) {
            not_before(next);
            return Step::Wait(wait);
        }
        if !self.opened {
            (self.people_heard, self.may_change_heard) = (false, None);
            self.asked_at = Some(now);
            let have = self.is_known().then(|| self.page.number());
            return Step::Open(OpenDocRequest { have });
        }
        if self.page.is_behind() {
            self.asked_up_to = self.page.known();
            return Step::Missed(self.page.number());
        }
        if !is_used {
            return Step::Close;
        }
        let beat_at = self.beat_at.filter(|at| *at > now);
        let on = self.page.number();
        if self.page.has_unsent() {
            if let Some(at) = beat_at {
                not_before(at);
            } else if let Some((Sent { id, edit }, cursor)) = self.page.next_to_send() {
                if self.sent_on_disk != Some(id) && !self.disk_fails {
                    return self.keep_all();
                }
                self.beat_at = Some(now + self.beat);
                return Step::Send(EditDocRequest {
                    id,
                    on,
                    edit,
                    cursor,
                });
            }
        } else if let Some(at) = self.page.cursor_to_tell() {
            if let Some(at) = beat_at {
                not_before(at);
            } else {
                self.beat_at = Some(now + self.beat);
                self.page.told_cursor();
                return Step::Point(DocCursorRequest { on, at });
            }
        }
        if let Some(due) = self.threads_due.filter(|_| self.page.has_views()) {
            if due <= now {
                self.threads_due = None;
                return Step::Threads;
            }
            not_before(due);
        }
        // Last: nothing that's written waits for it.
        if let Some(due) = self.keeping.due {
            if due <= now
                && let Some((page, is_new)) = self.newest_page()
            {
                return Step::KeepPage(Box::new(page), is_new);
            }
            not_before(due);
        }
        Step::Wait(wait)
    }

    /// Everything that's to be on disk, now.
    fn keep_all(&mut self) -> Step {
        (self.unkept, self.all_sent) = (None, None);
        self.on_disk = true;
        Step::Keep(self.doc.clone().zip(self.page.unsent()).map(Box::new))
    }

    /// It's asked anew who this device is to the server.
    fn cut_off(&mut self) {
        self.stops_being_live();
        self.turn += 1;
        self.opened = false;
        self.next = None;
        self.unanswered = 0;
        self.trouble = false;
        self.people.clear();
        self.more_people = 0;
        self.page.forget_told();
        self.page.forget_cursors();
        self.page.cursor_is_forgotten();
        self.changes += 1;
    }

    fn copy(&mut self, text: Option<String>, why: WhyCopied) {
        let Some(text) = text else { return };
        let title = self.doc.as_ref().map(|doc| doc.title.clone());
        self.new_copies.push(NewCopy {
            title: title.unwrap_or_default(),
            text,
            why,
        });
    }

    /// No answer, or one that says to come again: a while later.
    fn later(&mut self, error: &ApiError) {
        let after = match error {
            ApiError::Status {
                code: ErrorCode::RateLimited,
                retry_after_s,
                ..
            } => Duration::from_secs(retry_after_s.unwrap_or(5).clamp(1, 600)),
            _ => {
                self.trouble = true;
                self.show_kept();
                let longer = AGAIN_FIRST.saturating_mul(1 << self.unanswered.min(8));
                self.unanswered += 1;
                longer.min(AGAIN_LONGEST)
            }
        };
        self.next = Some(Instant::now() + after);
    }

    fn answered(&mut self) {
        self.unanswered = 0;
        self.trouble = false;
        self.next = None;
    }

    /// It isn't open there any more. Asked at once, but not over and over.
    fn open_again(&mut self) {
        self.cut_off();
        // Nor is it known whether you still see it.
        self.keeping.due = None;
        self.next = self.asked_at.map(|at| at + APART);
    }

    fn is_gone(&mut self) {
        // Nothing of it stays here but your own copy.
        let had = self.page.forget();
        self.copy(had, WhyCopied::Gone);
        self.cut_off();
        self.gone = true;
        self.doc = None;
        self.keeping = Keeping::forgotten();
    }

    fn was_opened(&mut self, turn: u64, answer: std::result::Result<OpenDocResponse, ApiError>) {
        let mut answer = match answer {
            Ok(answer) => answer,
            Err(e) if kept::sees_none(&e) => return self.is_gone(),
            Err(e) => return self.later(&e),
        };
        self.answered();
        self.gone = false;
        if let Some(text) = answer.text {
            let had = self.page.start_anew(answer.number, text);
            // Whoever only reads is sent the text however little they missed.
            let why = match self.may_change_heard.or(answer.doc.may_change) {
                Some(true) => WhyCopied::TooLate,
                _ => WhyCopied::ReadsOnly,
            };
            self.copy(had, why);
        }
        if self.page.hear(answer.edits).is_err() {
            return self.doesnt_fit();
        }
        self.page.goes_to(answer.number);
        self.beat = Duration::from_millis(answer.people.beat_ms).clamp(BEAT, BEAT * 20);
        if self.may_change_heard.is_some() {
            answer.doc.may_change = self.may_change_heard;
        }
        if answer.doc.may_change != Some(true) {
            let had = self.page.give_up();
            self.copy(had, WhyCopied::ReadsOnly);
        }
        self.doc = Some(answer.doc);
        self.was_given(turn == self.turn);
        // It says who wrote last.
        self.wrote = None;
        if turn != self.turn {
            // Cut off meanwhile: the text is right, and it isn't open.
            return;
        }
        self.opened = true;
        self.threads_due = Some(Instant::now());
        self.page.set_cursors(answer.device, answer.cursors);
        if !self.people_heard {
            self.people = answer.people.people;
            self.more_people = answer.people.more;
        }
    }

    /// These were written in it, by others or by you.
    fn hear(&mut self, edits: Vec<DocEditedDto>) -> std::result::Result<(), page::DoesntFit> {
        let new = edits.iter().filter(|e| e.number > self.page.number());
        if let Some(last) = new.max_by_key(|e| e.number) {
            self.wrote = Some(LastWrote {
                by: last.user_id,
                at: OffsetDateTime::now_utc(),
            });
            self.page_changed();
        }
        self.page.hear(edits)
    }

    /// You may change it from now on, or not any more.
    fn hear_may_change(&mut self, may: bool) {
        self.may_change_heard = Some(may);
        if !self.is_known() {
            return;
        }
        let Some(doc) = self.doc.as_mut().filter(|d| d.may_change != Some(may)) else {
            return;
        };
        doc.may_change = Some(may);
        if !may {
            // What's on its way may still have been in time. Once that's known, the rest is your
            // copy.
            self.open_again();
        }
    }

    /// What's here isn't what the server has: read all of it anew.
    fn doesnt_fit(&mut self) {
        tracing::error!("an edit from the server doesn't fit the doc: reading it anew");
        let had = self.page.forget();
        self.copy(had, WhyCopied::TooLate);
        self.doc = None;
        self.open_again();
    }

    /// The answer to an edit (`to_edit`), or to which ones were missed.
    fn heard_back(
        &mut self,
        to_edit: bool,
        answer: std::result::Result<DocEditsResponse, ApiError>,
    ) {
        let error = match answer {
            Ok(answer) => {
                self.answered();
                if self.hear(answer.edits).is_err() {
                    self.doesnt_fit();
                } else if !to_edit {
                    self.page.has_all(self.asked_up_to);
                }
                return;
            }
            Err(e) => e,
        };
        match &error {
            // It isn't open there any more, or not for writing: that's asked anew.
            ApiError::Status {
                code: ErrorCode::Conflict | ErrorCode::Forbidden,
                ..
            } => self.open_again(),
            ApiError::Status {
                code: ErrorCode::NotFound,
                ..
            } => self.is_gone(),
            // Only these are about the edit itself. Whatever else is said, by the server or by
            // something in front of it, such as 408 when it took too long, may be done already
            // or go through the next time: it's sent again, with the same id.
            ApiError::Status {
                code: ErrorCode::InvalidRequest | ErrorCode::PayloadTooLarge,
                ..
            } if to_edit => {
                let e = &error;
                tracing::warn!("the server didn't take an edit: {e}");
                let had = self.page.give_up();
                self.copy(had, WhyCopied::Refused);
            }
            _ => self.later(&error),
        }
    }
}

/// The docs that are open here, and those with something still to be sent.
#[derive(Default)]
pub(crate) struct LiveDocs {
    docs: Mutex<Docs>,
    views: AtomicU64,
    lists: lists::Lists,
}

#[derive(Default)]
struct Docs {
    connected: bool,
    open: HashMap<DocId, Arc<OpenDoc>>,
}

impl LiveDocs {
    fn lock(&self) -> MutexGuard<'_, Docs> {
        self.docs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `id`, which begins if it isn't open here: then with a job of its own. With a view if
    /// somebody looks at it.
    fn begin(sh: &Arc<Shared>, id: DocId, view: Option<u64>) -> Arc<OpenDoc> {
        let mut docs = sh.live_docs.lock();
        let connected = docs.connected;
        let (open, is_new) = match docs.open.get(&id) {
            Some(open) => (open.clone(), false),
            None => {
                let going = match sh.cache.unsent_docs(Some(id)) {
                    Ok(kept) => (kept.first()).map_or_else(
                        || Going::with_page(kept::read(sh, id), connected),
                        |kept| Going::kept(kept, connected),
                    ),
                    Err(e) => {
                        tracing::warn!("reading what's unsent of a doc failed: {e}");
                        Going {
                            unread: true,
                            ..Going::new(connected)
                        }
                    }
                };
                let open = Arc::new(OpenDoc {
                    id,
                    going: Mutex::new(going),
                    wake: Notify::new(),
                    events: sh.events.clone(),
                });
                docs.open.insert(id, open.clone());
                (open, true)
            }
        };
        if let Some(view) = view {
            open.lock().page.add_view(view);
        }
        drop(docs);
        if is_new && !sh.offline {
            sh.live_docs_jobs.spawn(run(sh.clone(), open.clone()));
        }
        open.wake.notify_one();
        open
    }

    fn get(&self, id: DocId) -> Option<Arc<OpenDoc>> {
        self.lock().open.get(&id).cloned()
    }

    fn all(&self) -> Vec<Arc<OpenDoc>> {
        self.lock().open.values().cloned().collect()
    }

    /// `open` is done with, unless somebody opened it just now.
    fn let_go(&self, open: &OpenDoc) -> bool {
        let mut docs = self.lock();
        let going = open.lock();
        let used = going.page.has_views() || going.page.has_unsent();
        if !used {
            docs.open.remove(&open.id);
        }
        !used
    }

    /// Off the gateway, nothing is told.
    pub(crate) fn disconnected(sh: &Shared) {
        sh.live_docs.lock().connected = false;
        for open in sh.live_docs.all() {
            {
                let mut going = open.lock();
                going.connected = false;
                going.cut_off();
                going.show_kept();
            }
            open.wake.notify_one();
            open.changed();
        }
        sh.live_docs.lists.disconnected(sh);
    }

    /// There's a new connection, to a server that has docs live or not: every page is opened
    /// again, and what's unsent of others is sent.
    pub(crate) fn connected(sh: &Arc<Shared>, has: bool) {
        sh.server_live_docs.store(has, Ordering::Relaxed);
        sh.live_docs.lock().connected = has;
        for open in sh.live_docs.all() {
            {
                let mut going = open.lock();
                going.connected = has;
                going.cut_off();
                going.gone = false;
                // Everyone connects again at once after the server restarted.
                going.next = Some(Instant::now() + a_moment());
            }
            open.wake.notify_one();
            open.changed();
        }
        sh.live_docs.lists.connected(sh, has);
        if !has {
            return;
        }
        match sh.cache.unsent_docs(None) {
            Ok(unsent) => {
                let here: HashSet<DocId> = sh.live_docs.lock().open.keys().copied().collect();
                for doc in unsent.into_iter().filter(|doc| !here.contains(&doc.id)) {
                    LiveDocs::begin(sh, doc.id, None);
                }
            }
            Err(e) => tracing::warn!("reading what's unsent of docs failed: {e}"),
        }
    }

    fn tell(sh: &Shared, id: DocId, change: impl FnOnce(&mut Going)) {
        let Some(open) = sh.live_docs.get(id) else {
            return;
        };
        {
            let mut going = open.lock();
            change(&mut going);
            going.changes += 1;
        }
        open.wake.notify_one();
        open.changed();
    }

    pub(crate) fn edited(sh: &Shared, edited: DocEdited) {
        LiveDocs::tell(sh, edited.doc_id, |going| {
            going.page.goes_to(edited.number);
            if !going.is_known() {
                return going.page.hold(edited.edits);
            }
            if going.hear(edited.edits).is_err() {
                going.doesnt_fit();
            }
        });
    }

    pub(crate) fn cursors(sh: &Shared, told: DocCursors) {
        LiveDocs::tell(sh, told.doc_id, |going| match going.opened {
            true => going.page.hear_cursors(told),
            false => going.page.hold_cursors(told),
        });
    }

    pub(crate) fn people(sh: &Shared, told: DocPeopleChanged) {
        LiveDocs::tell(sh, told.doc_id, |going| {
            going.people_heard = true;
            going.beat = Duration::from_millis(told.people.beat_ms).clamp(BEAT, BEAT * 20);
            going.people = told.people.people;
            going.more_people = told.people.more;
            let you = going.people.iter().find(|p| p.user_id == sh.user.id);
            if let Some(may) = you.map(|you| you.may_change) {
                going.hear_may_change(may);
            }
        });
    }

    /// This device isn't among those who have `doc` open any more: maybe they may open it again.
    /// Until the server gives it again it isn't kept, whether or not anyone still looks at it.
    pub(crate) fn over(sh: &Arc<Shared>, doc: DocId) {
        if sh.live_docs.get(doc).is_none() {
            // Left just now.
            let sh = sh.clone();
            crate::spawning::spawn(async move { kept::forget(&sh, doc).await });
            return;
        }
        LiveDocs::tell(sh, doc, |going| {
            going.open_again();
            going.gone = false;
            going.keeping.isnt_yours_for_now();
        });
    }

    /// What's said about `doc` changed.
    pub(crate) fn commented(sh: &Shared, doc: DocId) {
        LiveDocs::tell(sh, doc, |going| {
            going.threads_due = Some(Instant::now());
        });
    }

    pub(crate) fn has_title(sh: &Shared, doc: DocId, title: String) {
        LiveDocs::tell(sh, doc, |going| {
            if let Some(doc) = &mut going.doc {
                doc.title = title;
                going.page_changed();
            }
        });
    }
}

/// The jobs that see to docs, so that closing the app waits until each has kept what it has to.
#[derive(Clone, Default)]
pub(crate) struct Jobs(Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>);

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, Vec<tokio::task::JoinHandle<()>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn spawn(&self, job: impl Future<Output = ()> + Send + 'static) {
        let mut jobs = self.lock();
        jobs.retain(|job| !job.is_finished());
        jobs.push(crate::spawning::spawn(job));
    }

    /// Wait for all of them. They end once the client's `cancel` is cancelled.
    pub(crate) async fn end(&self) {
        let jobs = std::mem::take(&mut *self.lock());
        for job in jobs {
            let _ = job.await;
        }
    }
}

/// Wait until the server has everything that's written in docs here: `patience` at the most, and
/// not without a connection.
pub(crate) async fn all_sent(sh: &Shared, patience: Duration) {
    let mut events = sh.events.subscribe();
    let sent = async {
        loop {
            let connected = sh.live_docs.lock().connected;
            let mut docs = sh.live_docs.all().into_iter();
            if !connected || !docs.any(|open| open.lock().page.has_unsent()) {
                return;
            }
            if let Err(RecvError::Closed) = events.recv().await {
                return;
            }
        }
    };
    if tokio::time::timeout(patience, sent).await.is_err() {
        tracing::warn!("signing out with something in a doc that isn't sent");
    }
}

/// See to `open` until nobody shows it and the server has everything.
async fn run(sh: Arc<Shared>, open: Arc<OpenDoc>) {
    let path = format!("/v1/docs/{}", open.id);
    loop {
        let (step, turn) = {
            let mut going = open.lock();
            let step = going.step(Instant::now());
            (step, going.turn)
        };
        let on_disk = matches!(
            step,
            Step::Wait(_)
                | Step::Read
                | Step::Copy(_)
                | Step::Keep(_)
                | Step::KeepPage(..)
                | Step::ForgetPage
        );
        let step = take_step(&sh, &open, &path, step, turn);
        let step = async {
            match on_disk {
                true => step.await,
                false => keeping(&sh, &open, step).await,
            }
        };
        let done = tokio::select! {
            // First, so that what's to be written to disk is, whatever else happens.
            biased;
            done = step => done,
            () = sh.cancel.cancelled() => break,
        };
        if done {
            return;
        }
    }
    let (page, forgets) = {
        let mut going = open.lock();
        (going.newest_page(), going.keeping.forget_at.is_some())
    };
    if forgets {
        kept::forget(&sh, open.id).await;
    } else if let Some((page, is_new)) = page {
        kept::keep(&sh, page, is_new).await;
    }
    let mut tries = 0;
    // The app closes: what isn't sent, or not answered, is sent at the next start.
    loop {
        let step = {
            let mut going = open.lock();
            match going.new_copies.first() {
                Some(copy) => Step::Copy(copy.clone()),
                None if going.page.has_unsent() || going.on_disk => going.keep_all(),
                None => return,
            }
        };
        let last = matches!(step, Step::Keep(_));
        // One that can't be written isn't tried forever.
        if take_step(&sh, &open, &path, step, 0).await || last {
            return;
        }
        tries += 1;
        if tries >= 3 {
            return;
        }
    }
}

/// Keep `unsent` on disk, and nothing else of the doc.
async fn keep(sh: &Shared, open: &OpenDoc, unsent: Option<(DocSummaryDto, Unsent)>) {
    let sent = unsent.as_ref().and_then(|(_, unsent)| unsent.sent_id());
    let keeps = unsent.is_some();
    let kept = sh.cache.keep_unsent_doc(open.id, unsent).await;
    let mut going = open.lock();
    going.disk_fails = kept.is_err();
    match kept {
        Ok(()) => (going.on_disk, going.sent_on_disk) = (keeps, sent),
        Err(e) => {
            tracing::error!("keeping what's unsent of a doc failed: {e}");
            // Later. What was there may still be.
            going.on_disk = true;
            let now = Instant::now();
            (going.unkept, going.all_sent) = (keeps.then_some(now), Some(now));
        }
    }
}

/// Wait for `request`, and keep what's written meanwhile on disk: an answer can take long, and
/// the app can end before it comes.
async fn keeping(sh: &Shared, open: &OpenDoc, request: impl Future<Output = bool>) -> bool {
    let mut request = std::pin::pin!(request);
    loop {
        let due = async {
            loop {
                let since = open.lock().unkept;
                let Some(since) = since else {
                    open.wake.notified().await;
                    continue;
                };
                return tokio::time::sleep_until(since + KEEP_AFTER).await;
            }
        };
        tokio::select! {
            done = &mut request => return done,
            () = due => {}
        }
        let step = {
            let mut going = open.lock();
            match going.page.has_unsent() {
                true => going.keep_all(),
                false => {
                    going.unkept = None;
                    continue;
                }
            }
        };
        if let Step::Keep(unsent) = step {
            keep(sh, open, unsent.map(|kept| *kept)).await;
        }
    }
}

/// Do `step`. True once the doc is done with.
async fn take_step(sh: &Shared, open: &OpenDoc, path: &str, step: Step, turn: u64) -> bool {
    let api = &sh.api;
    match step {
        Step::Wait(until) => {
            let until = async {
                match until {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = until => {}
                () = open.wake.notified() => {}
            }
            return false;
        }
        Step::Read => match sh.cache.unsent_docs(Some(open.id)) {
            Ok(kept) => {
                let mut going = open.lock();
                going.unread = false;
                if let Some(kept) = kept.first() {
                    let mut read = Going::kept(kept, going.connected);
                    read.page.takes_views_of(&going.page);
                    (read.turn, read.changes) = (going.turn, going.changes);
                    *going = read;
                }
            }
            Err(e) => {
                tracing::error!("reading what's unsent of a doc failed again: {e}");
                tokio::time::sleep(AGAIN_FIRST).await;
                return false;
            }
        },
        Step::Copy(NewCopy { title, text, why }) => {
            let copied = sh.cache.add_doc_copy(open.id, title, text, why, now_ms());
            if let Err(e) = copied.await {
                tracing::error!("keeping a copy of a doc failed: {e}");
                tokio::time::sleep(AGAIN_FIRST).await;
                return false;
            }
            let mut going = open.lock();
            going.new_copies.remove(0);
            going.copies += 1;
            let _ = (sh.events).send(ClientEvent::DocCopiesChanged(Some(open.id)));
            // What wasn't sent went with it, and what was written since is kept anew.
            (going.on_disk, going.sent_on_disk) = (false, None);
            if going.page.has_unsent() {
                going.unkept.get_or_insert_with(Instant::now);
            }
        }
        Step::Keep(unsent) => {
            keep(sh, open, unsent.map(|kept| *kept)).await;
            return false;
        }
        Step::KeepPage(page, is_new) => {
            kept::keep(sh, *page, is_new).await;
            return false;
        }
        Step::ForgetPage => {
            let is_gone = kept::forget(sh, open.id).await;
            let again = (!is_gone).then(|| Instant::now() + kept::FORGET_AGAIN);
            open.lock().keeping.forget_at = again;
            return false;
        }
        Step::Open(request) => {
            let answer = async {
                let path = format!("{path}/open");
                let answer = api.send_json(Method::PUT, &path, &request).await?;
                let answer: OpenDocResponse = answer.json().await.map_err(transport)?;
                match answer.doc.id == open.id {
                    true => Ok(answer),
                    false => Err(ApiError::Transport("another doc was answered".into())),
                }
            };
            let answer = answer.await;
            open.lock().was_opened(turn, answer);
        }
        Step::Missed(after) => {
            let answer = api.get_json(&format!("{path}/edits?after={after}")).await;
            open.lock().heard_back(false, answer);
        }
        Step::Threads => {
            if !sh.server_doc_comments.load(Ordering::Relaxed) {
                return false;
            }
            let comments = format!("{path}/comments");
            let answer = tokio::time::timeout(THREADS_WITHIN, api.get_json(&comments)).await;
            let mut going = open.lock();
            let now = Instant::now();
            match answer {
                Ok(Ok(said)) => {
                    if !going.page.set_threads(said) {
                        going.threads_due.get_or_insert(now);
                    }
                }
                failed => {
                    if let Ok(Err(e)) = failed {
                        tracing::debug!("asking what's said about a doc failed: {e}");
                    }
                    going.threads_due.get_or_insert(now + THREADS_AGAIN);
                }
            }
        }
        Step::Send(request) => {
            let answer = async {
                let path = format!("{path}/edits");
                let answer = api.send_json(Method::POST, &path, &request).await?;
                answer.json().await.map_err(transport)
            };
            let answer = answer.await;
            open.lock().heard_back(true, answer);
        }
        Step::Point(request) => {
            // The next one says where it is then.
            let path = format!("{path}/cursor");
            if let Err(e) = api.send_json(Method::PUT, &path, &request).await {
                tracing::debug!("telling where the cursor is failed: {e}");
            }
            return false;
        }
        Step::Close => {
            let none = serde_json::json!({});
            let path = format!("{path}/open");
            if let Err(e) = api.send_json(Method::DELETE, &path, &none).await {
                // The server lets go of whoever has no connection.
                tracing::debug!("closing a doc failed: {e}");
            }
            let mut going = open.lock();
            going.cut_off();
            // It was kept as it was left.
            going.keeping.due = None;
            return false;
        }
        Step::Done => return sh.live_docs.let_go(open),
    }
    open.lock().changes += 1;
    open.changed();
    false
}

impl ClientHandle {
    /// Whether pages can be written in together (`docs.live.v1`): without it, save them whole
    /// with [`Self::save_doc`].
    pub fn server_has_live_docs(&self) -> bool {
        self.shared.server_live_docs.load(Ordering::Relaxed)
    }

    /// Open the page `doc` for as long as the answer is held. Others see that you're there. What
    /// you wrote in it and the server doesn't have is in it already. Needs a tokio runtime.
    pub fn open_doc(&self, doc: DocId) -> LiveDoc {
        let view = self.shared.live_docs.views.fetch_add(1, Ordering::Relaxed);
        LiveDoc {
            open: LiveDocs::begin(&self.shared, doc, Some(view)),
            shared: self.shared.clone(),
            view,
        }
    }

    /// Pretend that the server answered `answer` when `doc` was opened, for an app's tests with an
    /// offline client. What's told of it after that is said with [`Self::pretend_said`].
    #[cfg(feature = "testing")]
    pub fn pretend_doc_opened(&self, doc: DocId, answer: OpenDocResponse) {
        self.shared.server_live_docs.store(true, Ordering::Relaxed);
        LiveDocs::tell(&self.shared, doc, |going| {
            going.connected = true;
            let turn = going.turn;
            going.was_opened(turn, Ok(answer));
        });
    }

    /// Pretend that the server answered that there's no `doc`, or that you don't see it.
    #[cfg(feature = "testing")]
    pub fn pretend_doc_gone(&self, doc: DocId) {
        LiveDocs::tell(&self.shared, doc, Going::is_gone);
    }

    /// Pretend that the connection went, for the pages that are open.
    #[cfg(feature = "testing")]
    pub fn pretend_docs_disconnected(&self) {
        LiveDocs::disconnected(&self.shared);
    }

    /// How many docs have something written on this device that the server doesn't have: signing
    /// out deletes it. Not your copies ([`Self::doc_copies`]), which it deletes as well.
    pub fn unsent_docs(&self) -> usize {
        let here = self.shared.live_docs.all();
        let kept = self.shared.cache.unsent_docs(None).unwrap_or_else(|e| {
            tracing::warn!("reading what's unsent of docs failed: {e}");
            Vec::new()
        });
        let elsewhere = |kept: &&UnsentDoc| !here.iter().any(|open| open.id == kept.id);
        let elsewhere = kept.iter().filter(elsewhere).count();
        let unsent = here.iter().filter(|open| {
            let going = open.lock();
            // Not known, if it couldn't be read.
            going.unread || going.page.has_unsent()
        });
        unsent.count() + elsewhere
    }

    /// Pretend that what was written in `doc` couldn't be joined with it, as `text`.
    #[cfg(feature = "testing")]
    pub async fn pretend_doc_copy(&self, doc: DocId, title: &str, text: &str, why: WhyCopied) {
        let (title, text) = (title.to_owned(), text.to_owned());
        let copied = (self.shared.cache).add_doc_copy(doc, title, text, why, now_ms());
        if copied.await.is_ok() {
            LiveDocs::tell(&self.shared, doc, |going| going.copies += 1);
            let _ = self
                .shared
                .events
                .send(ClientEvent::DocCopiesChanged(Some(doc)));
        }
    }

    /// How many docs have something on this device's disk that the server doesn't have.
    #[cfg(feature = "testing")]
    pub fn keeps_unsent_docs(&self) -> usize {
        (self.shared.cache.unsent_docs(None)).map_or(0, |docs| docs.len())
    }

    /// Texts of yours that couldn't be joined with their page, the newest first. They stay until
    /// [`Self::forget_doc_copy`].
    pub fn doc_copies(&self) -> Result<Vec<DocCopy>> {
        self.shared.cache.doc_copies()
    }

    pub async fn forget_doc_copy(&self, id: i64) -> Result<()> {
        self.shared.cache.forget_doc_copy(id).await?;
        let _ = self.shared.events.send(ClientEvent::DocCopiesChanged(None));
        Ok(())
    }

    /// Call `doc` `title`, whatever is written in it meanwhile.
    pub async fn rename_doc(
        &self,
        doc: DocId,
        title: &str,
    ) -> std::result::Result<DocSaved, ClientError> {
        for _ in 0..3 {
            let now = self.doc(doc).await?;
            let saved = self.save_doc(&now, title, &now.text).await?;
            if saved != DocSaved::ChangedMeanwhile {
                return Ok(saved);
            }
        }
        Ok(DocSaved::ChangedMeanwhile)
    }
}
