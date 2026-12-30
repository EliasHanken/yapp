//! Typing together in docs (`docs.live.v1`, docs/plans/2026-12-27-docs.md, slice 12). What's
//! asked and answered is in [`yapp_protocol::docs_live`], who has a doc open in [`crate::hub`].
//!
//! - **One at a time per doc.** A doc people write in is held in memory ([`Live`]) behind a lock
//!   of its own. An edit is moved past those its device hadn't seen, stored, and passed on
//!   before the next one's turn, so everyone hears them in the order of their numbers.
//! - **Whoever was away** gets the edits they missed, to join what they wrote meanwhile. Those that
//!   aren't in memory are read before it's their turn ([`read_ahead`]), and only so many: nobody
//!   who types waits for that. Edits that aren't kept, or are too many, are answered alike: open
//!   the doc again, and at last with the whole text.
//! - **An answer means that it's stored.** Each edit is one short transaction. The whole text is
//!   stored after every [`STORE_AFTER`] edits, and once nobody writes for [`PAUSE`]. A server that
//!   starts again reads that and the edits after it.
//! - **Whoever only reads** gets the text as it is, and the edits since they opened the doc: older
//!   ones would say what was taken out of it, which is for those who may change it.
//! - **Who may** was asked when the device opened the doc, and holds until something changes it
//!   ([`recheck`], [`Seen`]): asking at each letter would read the workspace's whole tree.
//! - **Memory** is for the docs people write in: one that was only read goes after [`PAUSE`], and
//!   all of them together have so much ([`crate::app::Config::docs_in_memory`]).
//! - **A version** for History is made when nobody writes for [`VERSION_PAUSE`], and after
//!   [`VERSION_LONGEST`] of writing; never by reading.
//! - **Whoever saves whole pages** is given the text as it is with the number of its newest edit,
//!   and names both that and the version. What they changed in that text is moved past the edits
//!   since ([`save`]).

pub mod http;
mod store;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::{Duration, Instant};

use sqlx::PgConnection;
use tokio::sync::{Mutex, OwnedMutexGuard};
use yapp_domain::{
    DocEdit, DocEditId, DocEditPart, DocId, DocText, DocTitle, SessionId, Stays, UserId,
    WorkspaceId,
};
use yapp_protocol::agents::ChangeDocRequest;
use yapp_protocol::docs::{DocDto, SaveDocRequest};
use yapp_protocol::docs_live::{
    DOC_EDITS_KEPT_DAYS, DocCursorRequest, DocEditedDto, DocSelection, EditDocRequest,
    OpenDocResponse,
};
use yapp_protocol::http::AuditAction;

use super::tree::View;
use super::{comments, mentions, parsed, read, read_as, versions};
use crate::app::AppState;
use crate::error::AppError;
use crate::hub::{DocListsNow, DocReader, DocRefused, Opening, WriteRefused};
use crate::moderation::record_doc;
pub(super) use store::hold;

/// The whole text is stored after so many edits.
const STORE_AFTER: u64 = 20;
/// Nobody wrote for so long: the text is stored, and lists hear that the doc changed.
const PAUSE: Duration = Duration::from_secs(5);
/// A version is made when nobody wrote for so long, or after so much writing.
const VERSION_PAUSE: Duration = Duration::from_secs(5 * 60);
const VERSION_LONGEST: Duration = Duration::from_secs(30 * 60);
/// So many of a doc's edits are held in memory, for devices that are a little behind, and no more
/// than weigh this.
const HELD: usize = 200;
const HELD_BYTES: usize = 1024 * 1024;
/// What a page weighs in memory besides its text and its edits, about.
const PAGE_WEIGHS: usize = 1024;
/// A device that has a doc open and is further behind than this is told to open it again.
const MOST_BEHIND: u64 = 1_000;
/// One that opens a doc, and was away for longer than this, is sent the whole text: what was
/// written there meanwhile can't be joined then. It's two hours of one person who types without a
/// pause.
const MOST_MISSED: u64 = 50_000;
/// The same if what it missed weighs more, as it's stored. No more of a doc's edits is kept.
const MOST_MISSED_BYTES: usize = 4 * 1024 * 1024;
/// A part of an edit counts as so many characters, besides those it puts there
/// ([`LiveDocs::limit_sent`]).
const PART_COUNTS_AS: usize = 20;
/// How many parts are gone through at the most to move an edit past others: everyone else who
/// writes in the doc waits for it.
const MOST_MOVED_PAST: usize = 200_000;
/// How many edits are done again at the most to find the text that somebody wrote on, for the same
/// reason.
const MOST_DONE_AGAIN: usize = 5_000;

/// The docs people write in, or have just written in.
#[derive(Default)]
pub struct LiveDocs {
    docs: StdMutex<HashMap<DocId, Arc<Mutex<Held>>>>,
    /// Whoever finds out who sees what in a workspace, and has it take hold
    /// ([`LiveDocs::deciding`]).
    deciding: StdMutex<HashMap<WorkspaceId, Arc<Mutex<()>>>>,
    /// How many characters each person sent since when their count began ([`LiveDocs::limit_sent`]).
    sent: StdMutex<Counts>,
    /// How many bytes of edits were read for each from the database ([`read_ahead`]).
    read: StdMutex<Counts>,
    /// What all of `docs` weigh.
    bytes: Arc<AtomicUsize>,
}

type Counts = HashMap<UserId, Count>;

/// How much it was for somebody, until the count begins anew.
struct Count {
    until: Instant,
    so_far: usize,
}

/// Count `more` for `user`, `most` in each `window`, or refuse it.
fn count(
    all: &StdMutex<Counts>,
    user: UserId,
    more: usize,
    (most, window): (usize, Duration),
) -> Result<(), AppError> {
    let now = Instant::now();
    let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
    let anew = || Count {
        until: now + window,
        so_far: 0,
    };
    let count = all.entry(user).or_insert_with(anew);
    if count.until <= now {
        *count = anew();
    }
    if count.so_far.saturating_add(more) > most {
        return Err(AppError::RateLimited {
            retry_after_s: count.until.duration_since(now).as_secs() + 1,
            limit: None,
        });
    }
    count.so_far += more;
    Ok(())
}

/// A doc in memory, once it was read.
#[derive(Default)]
struct Held(Option<Live>);

/// A page's text as it is now.
struct Live {
    text: String,
    /// Of the newest edit.
    number: u64,
    /// The newest edits, in order.
    recent: VecDeque<DocEditedDto>,
    /// What those weigh.
    recent_bytes: usize,
    /// How far the stored text goes, and the newest version.
    stored: u64,
    in_version: u64,
    edited_at: Instant,
    /// Since it's in memory. If not, `edited_at` is when it was read.
    was_edited: bool,
    edited_by: Option<UserId>,
    /// Those who are noted already as authors of the next version ([`versions::wrote`]).
    authors: HashSet<UserId>,
    /// Lists haven't heard of the last change.
    untold: bool,
    /// Whom it mentions was last looked at after this edit.
    looked_at: u64,
    weighed: Weighed,
}

type HeldDoc = OwnedMutexGuard<Held>;

fn signed(number: u64) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

fn unsigned(number: i64) -> u64 {
    u64::try_from(number).unwrap_or(0)
}

pub(super) const OPEN_AGAIN: AppError = AppError::Conflict("open this doc again first");
const SOMEONE_ELSE: AppError =
    AppError::Conflict("someone else changed this doc while you were writing");

/// An app asks again after this, and keeps what was written.
const FULL: AppError = AppError::Unavailable(
    "too many pages are open on this server right now: try again in a minute",
);

fn refused_edit(e: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(e.to_string())
}

impl LiveDocs {
    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<DocId, Arc<Mutex<Held>>>> {
        self.docs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn all_deciding(&self) -> std::sync::MutexGuard<'_, HashMap<WorkspaceId, Arc<Mutex<()>>>> {
        self.deciding.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The turn to change who sees `workspace`'s docs, from before it's changed until it has
    /// taken hold: what was read first must not take hold last. Only for someone who may, or
    /// anybody could keep everyone there waiting. Take it before a connection to the database, as
    /// whoever has it needs one too.
    pub(super) async fn deciding(&self, workspace: WorkspaceId) -> OwnedMutexGuard<()> {
        let turn = self.all_deciding().entry(workspace).or_default().clone();
        turn.lock_owned().await
    }

    /// `doc`, for whoever's turn it is.
    async fn lock(&self, doc: DocId) -> HeldDoc {
        let held = self.all().entry(doc).or_default().clone();
        held.lock_owned().await
    }

    /// Count `chars` that `user` sends to be kept in docs, `most` of them in each `window`, or
    /// refuse them. How often they send is limited apart from that: a letter and a whole page are
    /// one edit each, and every one is kept for days.
    pub(crate) fn limit_sent(
        &self,
        user: UserId,
        chars: usize,
        limit: (usize, Duration),
    ) -> Result<(), AppError> {
        count(&self.sent, user, chars, limit)
    }

    /// Count the largest read there is for `user`, `times` of them in each `window`, or refuse it.
    /// How large it is shows only once it's read: then the rest is given back
    /// ([`Self::has_read`]).
    pub(crate) fn limit_read(
        &self,
        user: UserId,
        (times, window): (usize, Duration),
    ) -> Result<(), AppError> {
        let most = times.saturating_mul(MOST_MISSED_BYTES);
        count(&self.read, user, MOST_MISSED_BYTES, (most, window))
    }

    /// What was counted for `user` by [`Self::limit_read`] was only `bytes`.
    pub(super) fn has_read(&self, user: UserId, bytes: usize) {
        let mut all = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = all.get_mut(&user) {
            let rest = MOST_MISSED_BYTES.saturating_sub(bytes);
            count.so_far = count.so_far.saturating_sub(rest);
        }
    }

    /// How many docs are held in memory, and how many bytes that is, about.
    pub fn in_memory(&self) -> (usize, usize) {
        (self.all().len(), self.bytes.load(Ordering::Relaxed))
    }

    /// Room for one more doc in memory, of those `most` bytes there are for all: of what nobody
    /// writes in right now as much goes as it takes. What's in use may still grow past it.
    fn ensure_room(&self, most: usize) -> Result<(), AppError> {
        let is_full = || self.bytes.load(Ordering::Relaxed) >= most;
        if is_full() {
            self.let_go(|_, _| PAUSE);
        }
        match is_full() {
            true => Err(FULL),
            false => Ok(()),
        }
    }

    /// Let go of the docs that everything is done for, and that weren't written in or read into
    /// memory for as long as `stays` says.
    fn let_go(&self, stays: impl Fn(DocId, &Live) -> Duration) {
        self.all().retain(|doc, held| {
            // Nobody else can get at it while the list is locked.
            if Arc::strong_count(held) > 1 {
                return true;
            }
            let held = held.try_lock();
            let live = held.as_ref().ok().and_then(|held| held.0.as_ref());
            live.is_some_and(|live| {
                live.stored < live.number
                    || live.untold
                    || live.looked_at < live.number
                    || live.edited_at.elapsed() < stays(*doc, live)
            })
        });
    }

    /// Let go of what nobody uses. `open` are the docs that somebody has open.
    fn forget_idle(&self, open: &HashSet<DocId>) {
        let now = Instant::now();
        for counts in [&self.sent, &self.read] {
            let mut counts = counts.lock().unwrap_or_else(PoisonError::into_inner);
            counts.retain(|_, count| count.until > now);
        }
        // Nobody else can get at one while the list is locked.
        (self.all_deciding()).retain(|_, turn| Arc::strong_count(turn) > 1);
        // One that somebody wrote in stays for its version. One that was only read, as for its
        // comments, goes at once.
        self.let_go(|doc, live| match live.was_edited || open.contains(&doc) {
            true => VERSION_PAUSE,
            false => PAUSE,
        });
    }
}

/// The weight of one page in memory, among that of all.
#[derive(Default)]
struct Weighed {
    bytes: usize,
    of: Arc<AtomicUsize>,
}

impl Weighed {
    fn now(&mut self, bytes: usize) {
        self.of.fetch_add(bytes, Ordering::Relaxed);
        self.of.fetch_sub(self.bytes, Ordering::Relaxed);
        self.bytes = bytes;
    }
}

impl Drop for Weighed {
    fn drop(&mut self) {
        self.now(0);
    }
}

impl Held {
    /// What a change in memory goes along with.
    fn is_at(&self) -> Option<(u64, u64, u64)> {
        let live = self.0.as_ref()?;
        Some((live.number, live.stored, live.in_version))
    }

    /// The page `doc`, read if it isn't here yet, and there's room for it.
    async fn live(
        &mut self,
        state: &AppState,
        db: &mut PgConnection,
        doc: DocId,
    ) -> Result<&mut Live, AppError> {
        if self.0.is_none() {
            state.docs_live.ensure_room(state.config.docs_in_memory)?;
            let mut live = Live::stored(db, doc).await?;
            live.weighed.of = state.docs_live.bytes.clone();
            live.weigh();
            self.0 = Some(live);
        }
        self.0.as_mut().ok_or(AppError::NotFound)
    }
}

/// What a page says.
pub(super) struct Says {
    pub(super) text: String,
    /// Of its newest edit.
    pub(super) number: u64,
}

/// What the page `doc` says now, from what's stored: every edit is before anyone hears of it.
pub(super) async fn text_now(db: &mut PgConnection, doc: DocId) -> Result<Says, AppError> {
    let live = Live::stored(db, doc).await?;
    Ok(Says {
        text: live.text,
        number: live.number,
    })
}

/// What `edit` takes up in memory, about.
fn weight(edit: &DocEditedDto) -> usize {
    let parts = edit.edit.parts().iter();
    parts.map(|p| size_of::<DocEditPart>() + p.text.len()).sum()
}

impl Live {
    /// The page `doc`, as it's stored.
    async fn stored(db: &mut PgConnection, doc: DocId) -> Result<Live, AppError> {
        let was = store::stored(&mut *db, doc).await?;
        if !was.kind.is_page() {
            return Err(AppError::InvalidRequest(
                "a folder has no text of its own".into(),
            ));
        }
        let mut live = Live {
            text: was.body,
            number: unsigned(was.number),
            recent: VecDeque::new(),
            recent_bytes: 0,
            stored: unsigned(was.number),
            in_version: unsigned(was.in_version),
            edited_at: Instant::now(),
            was_edited: false,
            edited_by: None,
            authors: HashSet::new(),
            untold: false,
            looked_at: unsigned(was.in_version),
            weighed: Weighed::default(),
        };
        // Never many: the text is stored after so few.
        let all = (i64::MAX, i64::MAX);
        for edit in store::edits_after(db, doc, was.number, all).await? {
            let text = edit.edit.apply(&live.text);
            live.text = text.map_err(|e| {
                tracing::error!(%doc, number = edit.number, "a stored edit doesn't fit: {e}");
                AppError::Conflict("this doc can't be read right now")
            })?;
            live.keep(edit);
        }
        Ok(live)
    }

    /// Say what it weighs now. The edits' own parts aren't all of it, and an empty page is
    /// something too.
    fn weigh(&mut self) {
        let edits = self.recent_bytes + self.recent.len() * size_of::<DocEditedDto>();
        self.weighed.now(PAGE_WEIGHS + self.text.len() + edits);
    }

    /// `edit` is its newest.
    fn keep(&mut self, edit: DocEditedDto) {
        self.number = edit.number;
        self.edited_by = edit.user_id.or(self.edited_by);
        self.recent_bytes += weight(&edit);
        self.recent.push_back(edit);
        while self.recent.len() > HELD || self.recent_bytes > HELD_BYTES {
            let Some(gone) = self.recent.pop_front() else {
                return;
            };
            self.recent_bytes -= weight(&gone);
        }
    }

    /// Every edit after `after` is in memory.
    fn remembers(&self, after: u64) -> bool {
        self.number.saturating_sub(after) <= self.recent.len() as u64
    }

    /// The edits after `after`, of which `ahead` were read before ([`read_ahead`]): `None` if some
    /// aren't there, or it never was. Everyone waits for this, so it reads nothing.
    fn after(&self, after: u64, ahead: Vec<DocEditedDto>) -> Option<Vec<DocEditedDto>> {
        let missing = self.number.checked_sub(after)?;
        let first = self.recent.front().map_or(u64::MAX, |edit| edit.number);
        let mut edits = ahead;
        edits.retain(|edit| edit.number > after && edit.number < first);
        let recent = self.recent.iter().filter(|edit| edit.number > after);
        edits.extend(recent.cloned());
        (edits.len() as u64 == missing).then_some(edits)
    }

    /// The edits after `after`, for what's done now and then: everyone waits while those are read
    /// that aren't in memory, and no more than anyone may miss. `None` if some aren't there.
    async fn since(
        &self,
        db: &mut PgConnection,
        doc: DocId,
        after: u64,
    ) -> Result<Option<Vec<DocEditedDto>>, AppError> {
        let ahead = match self.remembers(after) {
            true => Vec::new(),
            false => {
                let bytes = i64::try_from(MOST_MISSED_BYTES).unwrap_or(i64::MAX);
                let limits = (signed(MOST_MISSED), bytes);
                store::edits_after(db, doc, signed(after), limits).await?
            }
        };
        Ok(self.after(after, ahead))
    }

    fn text_now(&self) -> store::TextNow<'_> {
        store::TextNow {
            number: signed(self.number),
            body: &self.text,
            in_version: signed(self.in_version),
            by: self.edited_by,
        }
    }

    /// Store `edit`, which leaves `text`, as the next one. If its id was there already nothing
    /// changes, and it answers false.
    async fn add(
        &mut self,
        db: &mut PgConnection,
        doc: DocId,
        edit: DocEditedDto,
        text: String,
    ) -> Result<bool, AppError> {
        if !store::add_edit(&mut *db, doc, &edit).await? {
            return Ok(false);
        }
        if let Some(by) = edit.user_id.filter(|by| !self.authors.contains(by)) {
            versions::wrote(&mut *db, doc, by).await?;
            self.authors.insert(by);
        }
        self.keep(edit);
        self.text = text;
        self.weigh();
        self.edited_at = Instant::now();
        self.was_edited = true;
        self.untold = true;
        // The first one too, so that it's known that there is something for a version.
        if self.number - self.stored >= STORE_AFTER || self.stored <= self.in_version {
            store::keep_text(db, doc, &self.text_now()).await?;
            self.stored = self.number;
        }
        Ok(true)
    }
}

/// The edits of `doc` after `after` (`None`: those in no version yet), for [`Live::after`], if
/// they aren't all in memory. Read while others go on writing. None if there are more than `most`.
/// However few they are, each may be as long as a page: what's read counts by its size.
async fn read_ahead(
    state: &AppState,
    user: UserId,
    doc: DocId,
    after: Option<u64>,
    most: u64,
) -> Result<Vec<DocEditedDto>, AppError> {
    let mut held = state.docs_live.lock(doc).await;
    if held.0.is_none() {
        let mut conn = state.pool.acquire().await?;
        held.live(state, &mut conn, doc).await?;
    }
    let Some(live) = &held.0 else {
        return Ok(Vec::new());
    };
    let after = after.unwrap_or(live.in_version);
    let behind = live.number.saturating_sub(after);
    if live.remembers(after) || behind > most {
        return Ok(Vec::new());
    }
    drop(held);
    let mut conn = state.pool.acquire().await?;
    // Not before there's a connection: all that wait for one would count as the largest.
    state.limit_doc_catching_up(user)?;
    let bytes = i64::try_from(MOST_MISSED_BYTES).unwrap_or(i64::MAX);
    let limits = (signed(most), bytes);
    let edits = store::edits_after(&mut conn, doc, signed(after), limits).await?;
    state
        .docs_live
        .has_read(user, edits.iter().map(weight).sum());
    Ok(edits)
}

/// `own`, and a cursor in the text it leaves, moved past the edits `since`. `None` if they'd keep
/// others waiting ([`MOST_MOVED_PAST`]).
fn moved_past(
    mut own: DocEdit,
    mut cursor: Option<DocSelection>,
    since: &[DocEditedDto],
) -> Option<(DocEdit, Option<DocSelection>)> {
    let mut gone_through = 0;
    for earlier in since {
        gone_through += own.parts().len() + earlier.edit.parts().len();
        if gone_through > MOST_MOVED_PAST {
            return None;
        }
        let (theirs, moved) = DocEdit::past_each_other(&earlier.edit, &own);
        own = moved;
        cursor = cursor.map(|at| at.moved_past(&theirs, Stays::Before));
    }
    Some((own, cursor))
}

/// `user`'s device `session` shows `doc` from now on, and has it up to the edit `have`.
async fn open(
    state: &AppState,
    (user, session): (UserId, SessionId),
    doc: DocId,
    have: Option<u64>,
) -> Result<OpenDocResponse, AppError> {
    // What they see can change just as it's asked, but not each time.
    for _ in 0..5 {
        let asked = Instant::now();
        let mut conn = state.pool.acquire().await?;
        let view = View::at(&mut conn, user, doc).await?;
        if !view.item(doc)?.kind.is_page() {
            return Err(AppError::InvalidRequest(
                "a folder has no text of its own".into(),
            ));
        }
        // Not while waiting: whoever's turn it is needs one.
        drop(conn);
        let may_change = view.may_change(Some(doc)).is_ok();
        let have = have.filter(|have| {
            let told_since = state.hub.doc_told_since(user, session, doc);
            may_change || told_since.is_some_and(|since| since <= *have)
        });
        let ahead = match have {
            Some(have) => read_ahead(state, user, doc, Some(have), MOST_MISSED).await?,
            None => Vec::new(),
        };
        let mut held = state.docs_live.lock(doc).await;
        let mut conn = state.pool.acquire().await?;
        let live = held.live(state, &mut conn, doc).await?;
        let summary = view.told(read(&mut conn, doc, None).await?.summary);
        let since = have.and_then(|have| live.after(have, ahead));
        let opening = Opening {
            user,
            session,
            workspace: view.workspace,
            doc,
            may_change: summary.may_change == Some(true),
            asked,
        };
        // While it's this doc's turn: every edit after `number` reaches the device.
        let company = match state.hub.open_doc(opening, live.number) {
            Ok(company) => company,
            Err(DocRefused::AskAgain) => continue,
            Err(DocRefused::TooMany) => {
                return Err(AppError::InvalidRequest(
                    "too many docs are open on this device: close one first".into(),
                ));
            }
        };
        let (number, text) = (live.number, since.is_none().then(|| live.text.clone()));
        drop(held);
        return Ok(OpenDocResponse {
            doc: summary,
            number,
            text,
            edits: for_viewer(state, user, since.unwrap_or_default()),
            device: company.device,
            people: company.people,
            cursors: company.cursors,
        });
    }
    Err(AppError::Conflict(
        "who sees this doc is being changed: try again",
    ))
}

/// `edits` as `viewer` gets them: without the names of those with a block between them.
fn for_viewer(state: &AppState, viewer: UserId, edits: Vec<DocEditedDto>) -> Vec<DocEditedDto> {
    let authors: HashSet<UserId> = edits.iter().filter_map(|edit| edit.user_id).collect();
    let hidden = state.hub.hidden_from(viewer, authors);
    let edits = edits.into_iter().map(|edit| DocEditedDto {
        user_id: edit.user_id.filter(|user| !hidden.contains(user)),
        ..edit
    });
    edits.collect()
}

fn ensure_open(may: Result<(), WriteRefused>) -> Result<(), AppError> {
    match may {
        Ok(()) => Ok(()),
        Err(WriteRefused::NotOpen) => Err(OPEN_AGAIN),
        Err(WriteRefused::ReadsOnly) => Err(AppError::Forbidden),
    }
}

/// Do `work` on the page `doc` when it's its turn. What was stored is read again after anything
/// went wrong, so what's in memory is never ahead of it or behind.
macro_rules! in_turn {
    ($state:expr, $doc:expr, $live:ident => $work:expr) => {{
        let mut held = $state.docs_live.lock($doc).await;
        let mut $live = Held(held.0.take());
        let before = $live.is_at();
        let done: Result<_, AppError> = $work.await;
        let gone = matches!(done, Err(AppError::Internal(_) | AppError::NotFound));
        // A refusal after a change in here would leave what isn't stored.
        if done.is_ok() || !gone && (before.is_none() || $live.is_at() == before) {
            held.0 = $live.0;
        }
        done
    }};
}

mod changes;
pub(crate) use changes::Writer;

/// Make the changes `req` names in `doc`, as the agent `writer`, all of them or none: the number of
/// the page's edit with them in it. The caller asked [`yapp_domain::check_changes`].
pub(crate) async fn change(
    state: &AppState,
    writer: &Writer,
    doc: DocId,
    req: &ChangeDocRequest,
) -> Result<u64, AppError> {
    // First without waiting: only those who may change it hold others up.
    let view = View::now_at(state, writer.bot, doc).await?;
    view.agent_may_change(doc)?;
    let changed = in_turn!(state, doc, live => {
        changes::change_held(state, writer, doc, req, &mut live)
    })?;
    match changed {
        changes::Changed::Done(number) => Ok(number),
        // Looking for what comes near keeps nobody waiting any more.
        changes::Changed::Refused(why, text) => Err(changes::refusal(why, &text)),
    }
}

/// Put `req`'s edit into `doc`, from `user`'s device `session`. Answers with every edit after the
/// one it was made on, itself among them.
async fn edit(
    state: &AppState,
    device: (UserId, SessionId),
    doc: DocId,
    req: EditDocRequest,
) -> Result<Vec<DocEditedDto>, AppError> {
    ensure_open(state.hub.may_write(device.0, device.1, doc))?;
    let ahead = read_ahead(state, device.0, doc, Some(req.on), MOST_BEHIND).await?;
    let edits = in_turn!(state, doc, live => {
        edit_held(state, device, doc, (req, ahead), &mut live)
    })?;
    Ok(for_viewer(state, device.0, edits))
}

async fn edit_held(
    state: &AppState,
    (user, session): (UserId, SessionId),
    doc: DocId,
    (req, ahead): (EditDocRequest, Vec<DocEditedDto>),
    held: &mut Held,
) -> Result<Vec<DocEditedDto>, AppError> {
    let mut tx = state.pool.begin().await?;
    let live = held.live(state, &mut tx, doc).await?;
    // Now that it's their turn: they may have lost the doc while they waited. Before anything of it
    // is answered, also to an edit that's sent again.
    ensure_open(state.hub.may_write(user, session, doc))?;
    let mut edits = live.after(req.on, ahead).ok_or(OPEN_AGAIN)?;
    if let Some(known) = edits.iter().find(|edit| edit.id == req.id) {
        // Sent again: the answer got lost.
        return match known.user_id == Some(user) {
            true => Ok(edits),
            false => Err(refused_edit("another edit has this id")),
        };
    }
    let (own, cursor) = moved_past(req.edit, req.cursor, &edits).ok_or(OPEN_AGAIN)?;
    if !own.fits() {
        return Err(refused_edit("too much of this changed meanwhile"));
    }
    let text = own.apply_to_doc(&live.text).map_err(refused_edit)?;
    let edited = DocEditedDto {
        number: live.number + 1,
        id: req.id,
        user_id: Some(user),
        edit: own,
    };
    if !live.add(&mut tx, doc, edited.clone(), text).await? {
        // It's there, but before the one it says it was made on: this device had it already.
        let by = store::edit_by(&mut tx, doc, req.id).await?;
        return match by == Some(user) {
            true => Err(OPEN_AGAIN),
            false => Err(refused_edit("another edit has this id")),
        };
    }
    tx.commit().await?;
    let cursor = cursor.map(|at| live.within(at));
    let from = Some((session, cursor));
    state.hub.doc_edited(doc, edited.clone(), from);
    edits.push(edited);
    Ok(edits)
}

/// The edits of `doc` after `after`, for a device that missed some.
async fn missed(
    state: &AppState,
    (user, session): (UserId, SessionId),
    doc: DocId,
    after: u64,
) -> Result<Vec<DocEditedDto>, AppError> {
    let open = || match state.hub.may_read_after(user, session, doc, after) {
        true => Ok(()),
        false => Err(OPEN_AGAIN),
    };
    open()?;
    let ahead = read_ahead(state, user, doc, Some(after), MOST_BEHIND).await?;
    let mut held = state.docs_live.lock(doc).await;
    let mut conn = state.pool.acquire().await?;
    let edits = held.live(state, &mut conn, doc).await?.after(after, ahead);
    drop(held);
    open()?;
    Ok(for_viewer(state, user, edits.ok_or(OPEN_AGAIN)?))
}

/// `user`'s cursor on the device `session` is at `req`'s place. Never stored. One in a text that's
/// too old to say where that is now is left out: the next one comes soon.
async fn cursor(
    state: &AppState,
    (user, session): (UserId, SessionId),
    doc: DocId,
    req: DocCursorRequest,
) -> Result<(), AppError> {
    ensure_open(state.hub.may_write(user, session, doc))?;
    let mut held = state.docs_live.lock(doc).await;
    let Some(live) = &mut held.0 else {
        return Ok(());
    };
    let behind = live.number.checked_sub(req.on);
    let since = behind.and_then(|n| live.recent.len().checked_sub(usize::try_from(n).ok()?));
    if let Some(since) = since {
        let edits = live.recent.iter().skip(since);
        let at = edits.fold(req.at, |at, edit| at.moved_past(&edit.edit, Stays::Before));
        state.hub.doc_cursor(user, session, doc, live.within(at));
    }
    Ok(())
}

impl Live {
    fn within(&self, at: DocSelection) -> DocSelection {
        let len = self.text.chars().count();
        DocSelection {
            from: at.from.min(len),
            to: at.to.min(len),
        }
    }

    /// Make a version of the text as it is, called `title`, or as the one before it.
    async fn make_version(
        &mut self,
        tx: &mut PgConnection,
        doc: DocId,
        title: Option<&DocTitle>,
        by: Option<UserId>,
    ) -> Result<(), AppError> {
        let (newest, was, body) = store::newest_version(&mut *tx, doc).await?;
        let title = title.unwrap_or(&was);
        if *title != was || body != self.text {
            let written = (title, self.text.as_str());
            let authors = versions::add(&mut *tx, doc, newest, written, by).await?;
            let workspace = store::workspace_of(&mut *tx, doc).await?;
            let action = AuditAction::DocChanged;
            for other in authors.into_iter().filter(|author| Some(*author) != by) {
                record_doc(&mut *tx, workspace, other, action, was.as_str(), doc).await?;
            }
            if let Some(by) = by {
                let detail = match *title == was {
                    true => title.as_str().to_owned(),
                    false => format!("{} to {}", was.as_str(), title.as_str()),
                };
                record_doc(&mut *tx, workspace, by, action, &detail, doc).await?;
            }
        } else {
            versions::wrote_nothing(&mut *tx, doc, newest).await?;
        }
        self.authors.clear();
        if let Some(oldest) = comments::oldest(&mut *tx, doc).await?
            && oldest < self.number
        {
            // Edits up to here may go from now on.
            let edits = self.since(&mut *tx, doc, oldest).await?;
            comments::bring_along(&mut *tx, doc, self.number, edits).await?;
        }
        self.in_version = self.number;
        if self.number > 0 {
            store::keep_text(tx, doc, &self.text_now()).await?;
        }
        self.stored = self.number;
        Ok(())
    }

    /// Make one if there are edits that are in none yet, by whoever made the last.
    async fn version_of_what_was_typed(
        &mut self,
        tx: &mut PgConnection,
        doc: DocId,
    ) -> Result<(), AppError> {
        if self.in_version == self.number {
            return Ok(());
        }
        let by = match self.edited_by {
            Some(by) => Some(by),
            None => store::last_by(&mut *tx, doc).await?,
        };
        self.make_version(tx, doc, None, by).await
    }
}

/// Make a version of `doc` as it is now, if it has edits that are in none yet.
async fn version_now(state: &AppState, doc: DocId) -> Result<(), AppError> {
    in_turn!(state, doc, live => async {
        let mut tx = state.pool.begin().await?;
        let live = live.live(state, &mut tx, doc).await?;
        live.version_of_what_was_typed(&mut tx, doc).await?;
        tx.commit().await?;
        Ok(())
    })
}

/// Save the page `doc` as `actor` wrote it on the text `req` names, from an app that saves whole
/// pages: `Conflict` if somebody saved another version since. What it changed there is moved past
/// what others typed since. Saving what's there already changes nothing.
pub(super) async fn save(
    state: &AppState,
    actor: UserId,
    doc: DocId,
    req: &SaveDocRequest,
) -> Result<DocDto, AppError> {
    let (title, text) = parsed(&req.title, &req.text)?;
    let mut conn = state.pool.acquire().await?;
    // First without waiting: only those who may change it hold others up.
    View::at(&mut conn, actor, doc)
        .await?
        .may_change(Some(doc))?;
    drop(conn);
    let ahead = read_ahead(state, actor, doc, None, MOST_MISSED).await?;
    let (saved, renamed) = in_turn!(state, doc, live => {
        save_held(state, actor, doc, (req, ahead), (&title, &text), &mut live)
    })?;
    if let Some(renamed) = renamed {
        let place = saved.summary.workspace_id;
        let title = renamed.then(|| saved.summary.title.clone());
        state.hub.doc_changed(place, doc, title);
    }
    Ok(saved)
}

impl Live {
    /// The text that `req` was written on, and the edits since, of those in no version yet (`new`).
    /// `newest` is the newest version, called `title`, which says `body`.
    async fn written_on(
        &self,
        db: &mut PgConnection,
        doc: DocId,
        req: &SaveDocRequest,
        (newest, title, body): (i32, &DocTitle, &str),
        mut new: Vec<DocEditedDto>,
    ) -> Result<(String, Vec<DocEditedDto>), AppError> {
        // Without a number it can only be the version itself. If there's more by now, whoever wrote
        // it may have seen that or not, and their text would be put in twice.
        let on = match req.number {
            Some(on) => on,
            None if new.is_empty() => self.in_version,
            None => return Err(SOMEONE_ELSE),
        };
        if !(self.in_version..=self.number).contains(&on) {
            return Err(SOMEONE_ELSE);
        }
        if i64::from(newest) != i64::from(req.version) {
            // A version made of just what they read isn't somebody else's.
            let was = store::title_of(db, doc, req.version).await?;
            if req.number != Some(self.in_version) || was.as_deref() != Some(title.as_str()) {
                return Err(SOMEONE_ELSE);
            }
        }
        if on == self.number {
            return Ok((self.text.clone(), Vec::new()));
        }
        let since = new.split_off(new.partition_point(|edit| edit.number <= on));
        if new.len() > MOST_DONE_AGAIN {
            return Err(SOMEONE_ELSE);
        }
        let text = (new.iter()).try_fold(body.to_owned(), |text, edit| edit.edit.apply(&text));
        Ok((text.map_err(refused_edit)?, since))
    }
}

/// [`save`], when it's the doc's turn. Also whether the title is another one now; `None` if
/// nothing changed.
async fn save_held(
    state: &AppState,
    actor: UserId,
    doc: DocId,
    (req, ahead): (&SaveDocRequest, Vec<DocEditedDto>),
    (title, text): (&DocTitle, &DocText),
    held: &mut Held,
) -> Result<(DocDto, Option<bool>), AppError> {
    let mut tx = state.pool.begin().await?;
    let (newest, was, body) = store::newest_version(&mut tx, doc).await?;
    let view = View::at(&mut tx, actor, doc).await?;
    view.may_change(Some(doc))?;
    let live = held.live(state, &mut tx, doc).await?;
    let new = live.after(live.in_version, ahead).ok_or(SOMEONE_ELSE)?;
    let version = (newest, &was, body.as_str());
    let (on, since) = live.written_on(&mut tx, doc, req, version, new).await?;
    let own = match store::says_the_same(&on, text) {
        true => DocEdit::default(),
        false => DocEdit::between(&on, text.as_str()),
    };
    if was == *title && own.is_empty() {
        return Ok((read_as(&mut tx, &view, doc, None).await?, None));
    }
    let mut added = None;
    if !own.is_empty() {
        let (own, _) = moved_past(own, None, &since).ok_or(SOMEONE_ELSE)?;
        if !own.fits() {
            return Err(SOMEONE_ELSE);
        }
        // What was typed until now stays in History, whatever this does to it.
        live.version_of_what_was_typed(&mut tx, doc).await?;
        let text = own.apply_to_doc(&live.text).map_err(refused_edit)?;
        let edited = DocEditedDto {
            number: live.number + 1,
            id: DocEditId::new(),
            user_id: Some(actor),
            edit: own,
        };
        live.add(&mut tx, doc, edited.clone(), text).await?;
        added = Some(edited);
    }
    live.make_version(&mut tx, doc, Some(title), Some(actor))
        .await?;
    let saved = read_as(&mut tx, &view, doc, None).await?;
    tx.commit().await?;
    live.untold = false;
    if let Some(edited) = added {
        state.hub.doc_edited(doc, edited, None);
    }
    Ok((saved, Some(was != *title)))
}

/// Who still has which doc open once a change to a workspace's tree is committed, and whose list
/// is another one: read in that change, and to take hold right after it.
pub(super) struct Seen {
    sees: HashMap<DocReader, bool>,
    lists: DocListsNow,
}

/// What those who show `workspace`'s list see of it, now that `docs` changed.
pub(super) async fn lists_now(
    state: &AppState,
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    docs: Vec<DocId>,
) -> Result<DocListsNow, AppError> {
    let listing = state.hub.docs_listed_by(workspace);
    let views = match listing.is_empty() {
        true => HashMap::new(),
        false => View::of_each(tx, listing, workspace).await?,
    };
    let sees = (views.into_iter()).map(|(user, view)| (user, view.seen().collect()));
    Ok(DocListsNow {
        workspace,
        docs,
        sees: sees.collect(),
    })
}

impl Seen {
    /// As `tx` leaves it, which changed `docs`.
    pub(super) async fn after(
        state: &AppState,
        tx: &mut PgConnection,
        workspace: WorkspaceId,
        docs: Vec<DocId>,
    ) -> Result<Seen, AppError> {
        let readers = state.hub.doc_readers(|r| r.workspace == workspace);
        let sees = who_sees(&mut *tx, &readers).await?;
        let lists = lists_now(state, tx, workspace, docs).await?;
        Ok(Seen { sees, lists })
    }

    /// It's committed: whoever doesn't see a doc any more is out of it now.
    pub(super) fn take_hold(self, state: &AppState) {
        let here = |reader: DocReader| reader.workspace == self.lists.workspace;
        (state.hub).hold_docs(here, &self.sees, Some(&self.lists));
    }
}

/// Of `readers`, those who see their doc, and whether they may change it.
async fn who_sees(
    db: &mut PgConnection,
    readers: &[DocReader],
) -> Result<HashMap<DocReader, bool>, AppError> {
    let mut sees = HashMap::new();
    let places: HashSet<WorkspaceId> = readers.iter().map(|r| r.workspace).collect();
    for place in places {
        let here = || readers.iter().filter(|r| r.workspace == place);
        let users = here().map(|r| r.user).collect();
        let views = View::of_each(&mut *db, users, place).await?;
        for reader in here() {
            let view = views.get(&reader.user);
            if let Some(view) = view.filter(|view| view.item(reader.doc).is_ok()) {
                sees.insert(*reader, view.may_change(Some(reader.doc)).is_ok());
            }
        }
    }
    Ok(sees)
}

/// Whose right to change docs may be another one now.
#[derive(Debug, Clone, Copy)]
pub enum Whose<'a> {
    People(&'a [UserId]),
    /// Everyone's in it.
    Workspace(WorkspaceId),
    /// Nobody said that anything changed: it's looked at now and then.
    Anyones,
}

/// What some people may do changed: hold them to it in the docs they have open. A role
/// that went took them out already ([`crate::hub::Hub::docs_ask_again`]); this is for what a role
/// has no part in, like a time-out.
pub async fn recheck(state: &AppState, whose: Whose<'_>) {
    // Before looking who has one open: someone who's opening one is among them in a moment, with
    // what was found before this.
    match whose {
        Whose::People(users) => state.hub.docs_asked_before(users, None),
        Whose::Workspace(workspace) => state.hub.docs_asked_before(&[], Some(workspace)),
        Whose::Anyones => {}
    }
    let which = |reader: DocReader| match whose {
        Whose::People(users) => users.contains(&reader.user),
        Whose::Workspace(workspace) => reader.workspace == workspace,
        Whose::Anyones => true,
    };
    let readers = state.hub.doc_readers(which);
    let places: HashSet<WorkspaceId> = readers.iter().map(|r| r.workspace).collect();
    for place in places {
        // One look at a time, or an older one could have the last word.
        let _turn = state.docs_live.deciding(place).await;
        let here = |reader: DocReader| reader.workspace == place && which(reader);
        let readers = state.hub.doc_readers(here);
        let sees = async {
            let mut conn = state.pool.acquire().await?;
            who_sees(&mut conn, &readers).await
        };
        let sees = sees.await.unwrap_or_else(|e: AppError| {
            // Failing closed: they open it again, which asks anew.
            tracing::warn!(error = %e, "looking again at who sees the docs that are open failed");
            HashMap::new()
        });
        // Not whoever opened one meanwhile: nothing was read about them here, and they were asked
        // about on their own.
        let looked_at: HashSet<DocReader> = readers.into_iter().collect();
        (state.hub).hold_docs(|reader| looked_at.contains(&reader), &sees, None);
    }
}

/// Store the texts nobody is writing in any more, and tell lists that they changed.
async fn store_paused(state: &AppState) {
    let docs: Vec<DocId> = state.docs_live.all().keys().copied().collect();
    for doc in docs {
        let done: Result<(), AppError> = in_turn!(state, doc, live => async {
            let Some(live) = live.0.as_mut() else {
                return Ok(());
            };
            if live.edited_at.elapsed() < PAUSE {
                return Ok(());
            }
            if live.stored < live.number {
                let mut conn = state.pool.acquire().await?;
                store::keep_text(&mut conn, doc, &live.text_now()).await?;
                live.stored = live.number;
            }
            if live.looked_at < live.number {
                tell_mentioned(state, doc, live).await?;
            }
            if std::mem::take(&mut live.untold) {
                let mut conn = state.pool.acquire().await?;
                let place = store::workspace_of(&mut conn, doc).await?;
                state.hub.doc_changed(place, doc, None);
            }
            Ok(())
        });
        if let Err(e) = done
            && !matches!(e, AppError::NotFound)
        {
            tracing::warn!(error = %e, "storing a doc's text failed");
        }
    }
    state.docs_live.forget_idle(&state.hub.open_docs());
}

/// Tell those who are newly mentioned in `live`, the text of `doc`.
async fn tell_mentioned(state: &AppState, doc: DocId, live: &mut Live) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let last = mentions::last_look(&mut tx, doc).await?;
    let last = last.unwrap_or(live.looked_at);
    let edits = live.since(&mut tx, doc, last).await?;
    let place = (store::workspace_of(&mut tx, doc).await?, doc);
    let now = (live.number, live.text.as_str());
    let wrote = mentions::Wrote::Since(edits.as_deref());
    let told = mentions::in_page(&mut tx, place, now, wrote).await?;
    tx.commit().await?;
    live.looked_at = live.number;
    mentions::announce(state, &told);
    Ok(())
}

/// The page `doc` now: its newest edit, every edit after `after`, and its text. No edits if some
/// aren't there any more.
pub(super) async fn text_since(
    state: &AppState,
    user: UserId,
    doc: DocId,
    after: Option<u64>,
) -> Result<(u64, Option<Vec<DocEditedDto>>, String), AppError> {
    let ahead = match after {
        Some(_) => read_ahead(state, user, doc, after, MOST_MISSED).await?,
        None => Vec::new(),
    };
    let mut held = state.docs_live.lock(doc).await;
    let mut conn = state.pool.acquire().await?;
    let live = held.live(state, &mut conn, doc).await?;
    let edits = match after {
        Some(after) => live.after(after, ahead),
        None => Some(Vec::new()),
    };
    Ok((live.number, edits, live.text.clone()))
}

/// Make the versions that are due, and let go of what's older than it's kept.
async fn make_versions(state: &AppState) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    let due = store::due_for_a_version(&mut conn, VERSION_PAUSE, VERSION_LONGEST).await?;
    store::forget_old_edits(&mut conn, DOC_EDITS_KEPT_DAYS).await?;
    let most = i64::try_from(MOST_MISSED_BYTES).unwrap_or(i64::MAX);
    store::forget_most_edits(&mut conn, most).await?;
    drop(conn);
    for doc in due {
        match version_now(state, doc).await {
            Ok(()) | Err(AppError::NotFound) => {}
            Err(e) => tracing::warn!(error = %e, "making a version of a doc failed"),
        }
    }
    Ok(())
}

/// Do what's due for docs until the server stops: what the hub has to tell after a while, and
/// what's stored now and then.
pub fn spawn(state: AppState) {
    let (tx, mut due) = tokio::sync::mpsc::unbounded_channel();
    state.hub.on_docs_due(tx);
    let hub = state.hub.clone();
    let stop = state.shutdown.clone();
    tokio::spawn(async move {
        loop {
            let next = tokio::select! {
                next = due.recv() => next,
                () = stop.cancelled() => return,
            };
            let Some(next) = next else { return };
            let hub = hub.clone();
            // Detached on purpose: each waits for some seconds at most, and then says a frame.
            tokio::spawn(async move {
                tokio::time::sleep(next.after).await;
                hub.doc_due(next);
            });
        }
    });
    tokio::spawn(async move {
        let mut every =
            tokio::time::interval(Duration::from_secs(1).min(state.config.doc_upkeep_every));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut looked = Instant::now();
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            store_paused(&state).await;
            if looked.elapsed() >= state.config.doc_upkeep_every {
                looked = Instant::now();
                if let Err(e) = make_versions(&state).await {
                    tracing::warn!(error = %e, "looking for docs that are due a version failed");
                }
                // For what nobody told us of, like a time-out that ran out.
                recheck(&state, Whose::Anyones).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Live {
        Live {
            text: String::new(),
            number: 0,
            recent: VecDeque::new(),
            recent_bytes: 0,
            stored: 0,
            in_version: 0,
            edited_at: Instant::now(),
            was_edited: false,
            edited_by: None,
            authors: HashSet::new(),
            untold: false,
            looked_at: 0,
            weighed: Weighed::default(),
        }
    }

    fn putting(number: u64, text: &str) -> DocEditedDto {
        DocEditedDto {
            number,
            id: DocEditId::new(),
            user_id: None,
            edit: DocEdit::replacing(0, 0, text),
        }
    }

    #[test]
    fn many_letters_are_held_in_memory_and_few_whole_pages() {
        let mut live = live();
        for n in 1..=500 {
            live.keep(putting(n, "a"));
        }
        assert_eq!(live.recent.len(), HELD);
        let page = "漢".repeat(yapp_domain::MAX_DOC_CHARS);
        for n in 501..=600 {
            live.keep(putting(n, &page));
        }
        let held: usize = live.recent.iter().map(weight).sum();
        assert_eq!(held, live.recent_bytes);
        assert!(held <= HELD_BYTES && live.recent.len() >= 5);
        assert!(live.remembers(599) && !live.remembers(500));
    }

    #[test]
    fn what_was_read_ahead_joins_what_is_in_memory_or_isnt_used() {
        let mut live = live();
        for n in 1..=500 {
            live.keep(putting(n, "a"));
        }
        let ahead =
            |to: u64| -> Vec<DocEditedDto> { (101..=to).map(|n| putting(n, "a")).collect() };
        let numbers = |after, ahead| -> Option<Vec<u64>> {
            Some(live.after(after, ahead)?.iter().map(|e| e.number).collect())
        };
        // Some of those that were read are in memory too, or more came meanwhile.
        for to in [300, 301, 400, 500] {
            assert_eq!(numbers(100, ahead(to)), Some((101..=500).collect()));
        }
        assert_eq!(numbers(100, ahead(299)), None, "one is missing");
        assert_eq!(numbers(99, ahead(500)), None);
        assert_eq!(numbers(480, Vec::new()), Some((481..=500).collect()));
        assert_eq!(numbers(500, Vec::new()), Some(Vec::new()));
        assert_eq!(numbers(501, Vec::new()), None, "it never was");
    }

    #[test]
    fn an_edit_that_would_take_long_to_move_isnt_moved() {
        let part = |i: usize| DocEditPart {
            at: i * 2,
            removed: 1,
            text: String::new(),
        };
        let own =
            |parts: usize| DocEdit::try_from((0..parts).map(part).collect::<Vec<_>>()).unwrap();
        let since: Vec<DocEditedDto> = (1..=1_000).map(|n| putting(n, "a")).collect();
        assert!(moved_past(own(1), None, &since).is_some());
        assert!(moved_past(own(2_000), None, &since[..50]).is_some());
        assert!(moved_past(own(2_000), None, &since).is_none());
    }
}
