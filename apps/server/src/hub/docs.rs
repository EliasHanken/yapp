//! Who has a doc open, where their cursors are, and who shows a workspace's list of docs
//! (`docs.live.v1`, docs/plans/2026-12-27-docs.md, "Who has it open"). Nothing of it is stored.
//!
//! **Losing access:** a device has a doc open because [`crate::docs::live`] found that its person
//! sees it. Whatever may change that takes the device out under the hub's lock, before anything
//! else is sent, and tells it to open the doc again, which asks anew ([`Hub::docs_ask_again`],
//! [`Hub::hold_docs`]). An answer read before such a change isn't taken after it.
//!
//! **Pace:** what's to be told of a doc waits for its beat, so a device gets a few frames a
//! second however many type ([`Hub::doc_due`]). Letters are never dropped. Cursors are, for a
//! device that falls behind.
//!
//! **Not shown:** someone who shows as offline, until they write; and the two sides of a block
//! to each other.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use yapp_domain::{DocId, SessionId, Status, Stays, UserId, WorkspaceId};
use yapp_protocol::docs_live::{
    DocCursorDto, DocCursors, DocEdited, DocEditedDto, DocOpenDto, DocPeople, DocPeopleChanged,
    DocPersonDto, DocSelection, DocsOpen,
};
use yapp_protocol::gateway::{MAX_FRAME_BYTES, ServerFrame};

use super::{
    Conn, ConnId, EncodedFrame, Hub, Inner, PublishStats, REVOCATION_MEMORY, deliver, encode, merge,
};

/// Between two frames about a doc, and two edits of one device.
const BEAT: Duration = Duration::from_millis(150);
/// The same with more than [`MANY`] devices there.
const SLOW_BEAT: Duration = Duration::from_millis(500);
const MANY: usize = 20;
/// Between two frames about which docs are open.
const LIST_BEAT: Duration = Duration::from_secs(3);
/// How long somebody without a connection is still there.
pub const DOC_AWAY: Duration = Duration::from_secs(10);
/// Most docs one device has open.
const MAX_OPEN: usize = 20;
/// So many people are named of those who have a doc open. The rest are counted.
const NAMED: usize = 50;
/// So many are named in one `docs.open` in all, and so many docs are in it: with them it's under
/// [`MAX_FRAME_BYTES`].
const NAMED_IN_LIST: usize = 800;
const MAX_LISTED: usize = 300;
/// The same for one `doc.cursors`: what's more goes in another one.
const CURSORS_AT_ONCE: usize = 400;
const GONE_AT_ONCE: usize = 1_000;

type Device = (UserId, SessionId);

/// Something that's to be done after a while: [`Hub::doc_due`] does it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocsDue {
    pub after: Duration,
    what: Due,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    Doc(DocId),
    List(WorkspaceId),
    Away(Device),
}

/// Why a device doesn't have a doc open ([`Hub::open_doc`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocRefused {
    /// Who sees it may have changed since that was asked: ask again.
    AskAgain,
    /// It has [`MAX_OPEN`] open.
    TooMany,
}

/// Why a device can't write in a doc ([`Hub::may_write`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteRefused {
    /// It doesn't have it open (any more).
    NotOpen,
    /// Its person only reads.
    ReadsOnly,
}

/// A device that wants to have a doc open, and what was found for it.
#[derive(Debug, Clone, Copy)]
pub struct Opening {
    pub user: UserId,
    pub session: SessionId,
    pub workspace: WorkspaceId,
    pub doc: DocId,
    pub may_change: bool,
    /// Taken before it was asked whether they see it.
    pub asked: Instant,
}

/// Someone who has a doc open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocReader {
    pub user: UserId,
    pub workspace: WorkspaceId,
    pub doc: DocId,
}

/// Some of a workspace's docs were made, moved, deleted or closed: what those who show its list
/// see now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocListsNow {
    pub workspace: WorkspaceId,
    pub docs: Vec<DocId>,
    pub sees: HashMap<UserId, HashSet<DocId>>,
}

/// What a device that opened a doc hears of the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocCompany {
    pub device: u32,
    pub people: DocPeople,
    pub cursors: Vec<DocCursorDto>,
}

#[derive(Default)]
pub(super) struct Docs {
    open: HashMap<DocId, OpenDoc>,
    lists: HashMap<WorkspaceId, Lists>,
    /// When who sees docs last changed, for a minute: in a workspace, and for a person.
    changed: HashMap<WorkspaceId, Instant>,
    lost: HashMap<UserId, Instant>,
}

impl Docs {
    /// Whether what `user` sees in `workspace` may have changed since `asked`.
    fn is_stale(&self, user: UserId, workspace: WorkspaceId, asked: Instant) -> bool {
        let after = |at: Option<&Instant>| at.is_some_and(|at| *at >= asked);
        after(self.changed.get(&workspace)) || after(self.lost.get(&user))
    }

    fn forget_old(&mut self, now: Instant) {
        let recent = |at: &Instant| now.duration_since(*at) < REVOCATION_MEMORY;
        self.changed.retain(|_, at| recent(at));
        self.lost.retain(|_, at| recent(at));
    }
}

struct OpenDoc {
    workspace: WorkspaceId,
    devices: BTreeMap<Device, Reader>,
    /// How many came so far.
    came: u32,
    /// Of the newest edit told or waiting to be.
    number: u64,
    waiting: VecDeque<DocEditedDto>,
    /// Whose cursor moved, and whose is gone, since it was last told.
    moved: HashSet<u32>,
    gone: Vec<(u32, UserId)>,
    people_changed: bool,
    told_at: Option<Instant>,
    /// It will be looked at again.
    due: bool,
}

struct Reader {
    /// Any number that no other one there has: one that counts would say how many are there who
    /// don't show.
    device: u32,
    /// Who came before.
    came: u32,
    /// The doc's newest edit when they opened it: they're told those after it.
    since: u64,
    may_change: bool,
    /// They typed since they opened it.
    wrote: bool,
    /// They show as offline.
    hides: bool,
    cursor: Option<DocSelection>,
    /// Since when their device has no connection.
    away: Option<Instant>,
    /// Whom this device was last told of.
    told: Option<DocPeople>,
}

impl Reader {
    fn is_shown(&self) -> bool {
        self.wrote || !self.hides
    }

    /// Where others see them. Those who only look around are shown without writing.
    fn shown_cursor(&self) -> Option<DocSelection> {
        self.cursor.filter(|_| self.may_change && self.is_shown())
    }
}

impl OpenDoc {
    /// Who has it open, as `viewer` is told ([`Here::told`]).
    fn people(&self, here: &Here, viewer: UserId, hidden: &[UserId]) -> DocPeople {
        let (people, more) = here.told(viewer, hidden, NAMED);
        DocPeople {
            people,
            more,
            beat_ms: self.beat().as_millis().try_into().unwrap_or(u64::MAX),
        }
    }

    fn beat(&self) -> Duration {
        match self.devices.len() > MANY {
            true => SLOW_BEAT,
            false => BEAT,
        }
    }

    /// What its devices are called by now.
    fn numbers(&self) -> HashSet<u32> {
        self.devices.values().map(|reader| reader.device).collect()
    }

    fn has_news(&self) -> bool {
        self.people_changed
            || !self.waiting.is_empty()
            || !self.moved.is_empty()
            || !self.gone.is_empty()
    }

    fn take_out(&mut self, device: Device) {
        if let Some(reader) = self.devices.remove(&device) {
            self.moved.remove(&reader.device);
            if reader.shown_cursor().is_some() {
                self.gone.push((reader.device, device.0));
            }
            self.people_changed = true;
        }
    }
}

/// Who has a doc open, each once: those who may change it first, and of each kind who came first.
struct Here {
    people: Vec<Someone>,
    /// Where each is in `people`.
    places: HashMap<UserId, usize>,
    shown: usize,
}

#[derive(Clone, Copy)]
struct Someone {
    person: DocPersonDto,
    /// To the others.
    is_shown: bool,
}

impl Here {
    fn new(doc: &OpenDoc) -> Here {
        // Of several devices the one others see counts, and of those the first.
        let mut best: HashMap<UserId, &Reader> = HashMap::new();
        for ((user, _), reader) in &doc.devices {
            let counts = |r: &Reader| (!r.is_shown(), r.came);
            let held = best.entry(*user).or_insert(reader);
            if counts(reader) < counts(held) {
                *held = reader;
            }
        }
        let mut best: Vec<(UserId, &Reader)> = best.into_iter().collect();
        best.sort_by_key(|(_, reader)| (!reader.may_change, reader.came));
        let people = best.iter().map(|(user_id, reader)| Someone {
            person: DocPersonDto {
                user_id: *user_id,
                may_change: reader.may_change,
            },
            is_shown: reader.is_shown(),
        });
        let people: Vec<Someone> = people.collect();
        let places = people.iter().enumerate();
        Here {
            places: places.map(|(ix, p)| (p.person.user_id, ix)).collect(),
            shown: people.iter().filter(|p| p.is_shown).count(),
            people,
        }
    }

    fn get(&self, user: UserId) -> Option<&Someone> {
        self.people.get(*self.places.get(&user)?)
    }

    /// Up to `most` of them, for `viewer`, who is always among them if they're there, and how
    /// many more there are. `hidden` are those with a block between them and `viewer`, each once.
    fn told(&self, viewer: UserId, hidden: &[UserId], most: usize) -> (Vec<DocPersonDto>, u32) {
        let own = self.get(viewer);
        let hides = |user: &UserId| *user != viewer && hidden.contains(user);
        let seen = (self.people.iter())
            .filter(|p| p.person.user_id == viewer || p.is_shown && !hides(&p.person.user_id));
        let mut told: Vec<DocPersonDto> = seen.take(most).map(|p| p.person).collect();
        if let Some(own) = own.filter(|own| !told.contains(&own.person)) {
            told.truncate(most.saturating_sub(1));
            told.push(own.person);
        }
        let not_seen = hidden.iter().filter(|user| hides(user));
        let not_seen = not_seen.filter(|user| self.get(**user).is_some_and(|p| p.is_shown));
        let only_to_you = usize::from(own.is_some_and(|own| !own.is_shown));
        let all = (self.shown + only_to_you).saturating_sub(not_seen.count());
        let more = all.saturating_sub(told.len());
        (told, more.try_into().unwrap_or(u32::MAX))
    }
}

/// The devices that show a workspace's list of docs.
#[derive(Default)]
struct Lists {
    devices: HashMap<Device, Lister>,
    told_at: Option<Instant>,
    due: bool,
}

struct Lister {
    sees: HashSet<DocId>,
    told: Vec<DocOpenDto>,
}

/// What came of a change under the lock, to be finished without it.
#[derive(Default)]
pub(super) struct DocsOut {
    stats: PublishStats,
    dead: Vec<ConnId>,
    due: Vec<DocsDue>,
}

impl DocsOut {
    fn sent(&mut self, sent: (PublishStats, Vec<ConnId>)) {
        let so_far = (self.stats, std::mem::take(&mut self.dead));
        (self.stats, self.dead) = merge(so_far, sent);
    }

    fn later(&mut self, after: Duration, what: Due) {
        self.due.push(DocsDue { after, what });
    }
}

impl Inner {
    /// Those of a device's connections that speak `docs.live.v1`.
    fn doc_conns(&self, (user, session): Device) -> impl Iterator<Item = (&ConnId, &Conn)> {
        let conns = self.by_user.get(&user).into_iter().flatten();
        conns.filter(move |(id, _)| {
            let entry = self.conns.get(id);
            entry.is_some_and(|e| e.session == session && e.speaks_docs)
        })
    }

    fn tell_device(&self, device: Device, frame: &ServerFrame, out: &mut DocsOut) {
        if let Some(text) = encode(frame) {
            out.sent(deliver(self.doc_conns(device), &text));
        }
    }

    /// Of `here`, those with a block between them and `viewer`.
    fn hidden_in(&self, here: &Here, viewer: UserId) -> Vec<UserId> {
        let users = here.people.iter().map(|p| p.person.user_id);
        users
            .filter(|user| self.blocks.hidden(viewer, *user))
            .collect()
    }

    fn doc_cursors(
        &self,
        doc: &OpenDoc,
        viewer: UserId,
        which: impl Fn(u32) -> bool,
    ) -> Vec<DocCursorDto> {
        let shown = doc.devices.iter().filter(|(_, r)| which(r.device));
        let shown =
            shown.filter(|((user, _), _)| *user == viewer || !self.blocks.hidden(viewer, *user));
        shown
            .filter_map(|((user_id, _), reader)| {
                Some(DocCursorDto {
                    device: reader.device,
                    user_id: *user_id,
                    at: reader.shown_cursor()?,
                })
            })
            .collect()
    }

    /// Tell who has `id` open what's new, if it's time, or have it looked at again when it is.
    fn tell_doc(&mut self, id: DocId, now: Instant, out: &mut DocsOut) {
        let Some(mut doc) = self.docs.open.remove(&id) else {
            return;
        };
        if doc.devices.is_empty() {
            return self.list_changed(doc.workspace, now, out);
        }
        if doc.has_news() && !doc.due {
            let since = doc.told_at.map(|at| now.saturating_duration_since(at));
            let wait = since.and_then(|since| doc.beat().checked_sub(since));
            match wait.filter(|w| !w.is_zero()) {
                Some(wait) => {
                    doc.due = true;
                    out.later(wait, Due::Doc(id));
                }
                None => self.tell_doc_now(id, &mut doc, now, out),
            }
        }
        self.docs.open.insert(id, doc);
    }

    fn tell_doc_now(&mut self, id: DocId, doc: &mut OpenDoc, now: Instant, out: &mut DocsOut) {
        doc.told_at = Some(now);
        let edits: Vec<DocEditedDto> = std::mem::take(&mut doc.waiting).into();
        let moved = std::mem::take(&mut doc.moved);
        let gone = std::mem::take(&mut doc.gone);
        let people_changed = std::mem::take(&mut doc.people_changed);
        let devices: Vec<Device> = doc.devices.keys().copied().collect();
        let here = people_changed.then(|| Here::new(doc));
        let authors = edits.iter().filter_map(|e| e.user_id);
        let left = gone.iter().map(|(_, user)| *user);
        let users = devices.iter().map(|(user, _)| *user);
        // Asked once for all: for each reader anew, it's every two of them, and the hub waits.
        let blocked = (self.blocks).between(&users.chain(authors).chain(left).collect());
        // Nearly everyone is told the same, which is written once.
        type Frames = (Option<EncodedFrame>, Vec<EncodedFrame>);
        let mut same: HashMap<(Vec<UserId>, usize), Frames> = HashMap::new();
        let keeps_free = |conn: &Conn| conn.tx.max_capacity() / 4;
        for device in &devices {
            let viewer = device.0;
            let hidden = blocked.get(&viewer).cloned().unwrap_or_default();
            let mut news = None;
            if let Some(here) = &here {
                let people = doc.people(here, viewer, &hidden);
                let reader = doc.devices.get_mut(device);
                if let Some(reader) = reader.filter(|r| r.told.as_ref() != Some(&people)) {
                    reader.told = Some(people.clone());
                    let frame = ServerFrame::DocPeople(DocPeopleChanged { doc_id: id, people });
                    news = encode(&frame);
                }
            }
            // Whoever opened it while these waited has the text with some of them in it.
            let since = doc.devices.get(device).map_or(0, |reader| reader.since);
            let had = edits.partition_point(|edit| edit.number <= since);
            let (edited, cursors) = same.entry((hidden, had)).or_insert_with_key(|(hidden, _)| {
                let edits = edits.get(had..).unwrap_or_default();
                let edited = (!edits.is_empty()).then(|| edited(id, doc.number, edits, hidden));
                let cursors = self.doc_cursors(doc, viewer, |d| moved.contains(&d));
                let gone = gone.iter().filter(|(_, user)| !hidden.contains(user));
                let gone: Vec<u32> = gone.map(|(device, _)| *device).collect();
                (
                    edited.flatten(),
                    cursor_frames(id, doc.number, &cursors, &gone),
                )
            });
            if let Some(text) = edited {
                out.sent(deliver(self.doc_conns(*device), text));
            }
            for text in cursors {
                for (_, conn) in self.doc_conns(*device) {
                    if conn.tx.capacity() >= keeps_free(conn) {
                        // Full by now, or gone: whoever sends it something it needs finds out.
                        let _ = conn.tx.try_send(text.clone());
                    }
                }
            }
            if let Some(text) = news {
                out.sent(deliver(self.doc_conns(*device), &text));
            }
        }
        if people_changed {
            self.list_changed(doc.workspace, now, out);
        }
    }

    /// Which docs of `workspace` are open may have changed.
    fn list_changed(&mut self, workspace: WorkspaceId, now: Instant, out: &mut DocsOut) {
        let Some(lists) = self.docs.lists.get_mut(&workspace) else {
            return;
        };
        if lists.due {
            return;
        }
        let since = lists.told_at.map(|at| now.saturating_duration_since(at));
        let wait = since.and_then(|since| LIST_BEAT.checked_sub(since));
        // Never at once: a doc that's being told of isn't among the open ones just then.
        lists.due = true;
        out.later(wait.unwrap_or(Duration::ZERO), Due::List(workspace));
    }

    fn tell_lists(&mut self, workspace: WorkspaceId, now: Instant, out: &mut DocsOut) {
        let Some(mut lists) = self.docs.lists.remove(&workspace) else {
            return;
        };
        lists.told_at = Some(now);
        let open = self.docs.open.iter();
        let open = open.filter(|(_, doc)| doc.workspace == workspace);
        let mut open: Vec<(DocId, Here)> = open.map(|(id, doc)| (*id, Here::new(doc))).collect();
        open.sort_by_key(|(id, _)| *id);
        let here = open.iter().flat_map(|(_, here)| here.places.keys());
        let listing = lists.devices.keys().map(|(user, _)| user);
        // Once for all, as in `tell_doc_now`.
        let blocked = (self.blocks).between(&here.chain(listing).copied().collect());
        for (device, lister) in &mut lists.devices {
            let viewer = device.0;
            let hidden = blocked.get(&viewer).map_or(&[][..], Vec::as_slice);
            let seen = open.iter().filter(|(id, _)| lister.sees.contains(id));
            // Whoever hides is there only for themselves.
            let seen = seen.filter(|(_, here)| !here.told(viewer, hidden, 1).0.is_empty());
            let seen: Vec<_> = seen.take(MAX_LISTED).collect();
            let each = (NAMED_IN_LIST / seen.len().max(1)).clamp(1, NAMED);
            let docs = seen.into_iter().map(|(id, here)| {
                let (people, more) = here.told(viewer, hidden, each);
                DocOpenDto {
                    doc_id: *id,
                    people: people.iter().map(|p| p.user_id).collect(),
                    more,
                }
            });
            let docs: Vec<DocOpenDto> = docs.collect();
            if docs != lister.told {
                lister.told.clone_from(&docs);
                let frame = ServerFrame::DocsOpen(DocsOpen {
                    workspace_id: workspace,
                    docs,
                });
                self.tell_device(*device, &frame, out);
            }
        }
        self.docs.lists.insert(workspace, lists);
    }

    /// Take the devices `which` picks out of the docs they have open. With `told` they're asked
    /// to open them again.
    fn close_docs(
        &mut self,
        which: impl Fn(Device, WorkspaceId, DocId) -> bool,
        told: bool,
        now: Instant,
        out: &mut DocsOut,
    ) {
        let mut changed = Vec::new();
        for (id, doc) in &mut self.docs.open {
            let workspace = doc.workspace;
            let gone: Vec<Device> = (doc.devices.keys().copied())
                .filter(|device| which(*device, workspace, *id))
                .collect();
            for device in &gone {
                doc.take_out(*device);
            }
            if !gone.is_empty() {
                changed.push((*id, gone));
            }
        }
        for (id, gone) in changed {
            if told {
                for device in gone {
                    self.tell_device(device, &ServerFrame::DocOver { doc_id: id }, out);
                }
            }
            self.tell_doc(id, now, out);
        }
    }

    /// Something in the lists of a workspace changed: whoever saw one of those docs, or sees one
    /// now, asks for the list anew. Nobody else is told, or they'd know that something is there
    /// that they don't see.
    fn docs_changed(&mut self, now: &DocListsNow, out: &mut DocsOut) {
        let at = Instant::now();
        self.docs.forget_old(at);
        self.docs.changed.insert(now.workspace, at);
        let differs = |user: UserId, workspace: WorkspaceId, had: &HashSet<DocId>| {
            workspace == now.workspace
                && now
                    .sees
                    .get(&user)
                    .is_none_or(|sees| sees != had || now.docs.iter().any(|doc| sees.contains(doc)))
        };
        self.close_lists(differs, out);
    }

    /// Take the lists `which` picks from the devices that show them, which ask for them anew. It's
    /// told whose it is, of which workspace, and which docs they see.
    fn close_lists(
        &mut self,
        which: impl Fn(UserId, WorkspaceId, &HashSet<DocId>) -> bool,
        out: &mut DocsOut,
    ) {
        let mut gone = Vec::new();
        for (workspace, lists) in &mut self.docs.lists {
            lists.devices.retain(|device, lister| {
                let goes = which(device.0, *workspace, &lister.sees);
                if goes {
                    gone.push((*device, *workspace));
                }
                !goes
            });
        }
        self.docs.lists.retain(|_, lists| !lists.devices.is_empty());
        for (device, workspace_id) in gone {
            let frame = ServerFrame::DocsChanged { workspace_id };
            self.tell_device(device, &frame, out);
        }
    }

    /// What `users` see may have changed: they have no doc and no list open until they ask again.
    pub(super) fn docs_lost(&mut self, users: &[UserId], out: &mut DocsOut) {
        let now = Instant::now();
        self.docs.forget_old(now);
        self.docs.lost.extend(users.iter().map(|user| (*user, now)));
        self.close_docs(|(user, _), _, _| users.contains(&user), true, now, out);
        self.close_lists(|user, _, _| users.contains(&user), out);
    }

    /// `session` was signed out.
    pub(super) fn docs_signed_out(&mut self, session: SessionId, out: &mut DocsOut) {
        let now = Instant::now();
        self.close_docs(|(_, s), _, _| s == session, false, now, out);
        self.docs.lists.retain(|_, lists| {
            lists.devices.retain(|(_, s), _| *s != session);
            !lists.devices.is_empty()
        });
    }

    /// A connection of `device` ended. Without another one it's taken out of its docs after a
    /// moment, unless it opens them again.
    pub(super) fn docs_disconnected(&mut self, device: Device, out: &mut DocsOut) {
        if self.doc_conns(device).next().is_some() {
            return;
        }
        self.docs.lists.retain(|_, lists| {
            lists.devices.remove(&device);
            !lists.devices.is_empty()
        });
        let now = Instant::now();
        let docs = self.docs.open.values_mut();
        let mut any = false;
        for reader in docs.filter_map(|doc| doc.devices.get_mut(&device)) {
            reader.away.get_or_insert(now);
            any = true;
        }
        if any {
            out.later(DOC_AWAY, Due::Away(device));
        }
    }

    /// Whether others see `users` may have changed: they show as offline or don't any more, or
    /// there's a block between two of them.
    pub(super) fn docs_shown_changed(&mut self, users: &[UserId], out: &mut DocsOut) {
        let hides: HashMap<UserId, bool> = (users.iter())
            // Someone whose connection is gone stays as they were, for as long as they're there.
            .filter(|user| self.by_user.contains_key(user))
            .map(|user| (*user, self.status_of(*user) == Status::Offline))
            .collect();
        let mut changed = Vec::new();
        for (id, doc) in &mut self.docs.open {
            let mut any = false;
            for ((user, _), reader) in &mut doc.devices {
                if users.contains(user) {
                    any = true;
                    reader.hides = hides.get(user).copied().unwrap_or(reader.hides);
                    if reader.cursor.is_some() {
                        doc.moved.insert(reader.device);
                    }
                }
            }
            if any {
                doc.people_changed = true;
                changed.push(*id);
            }
        }
        let now = Instant::now();
        for id in changed {
            self.tell_doc(id, now, out);
        }
    }
}

/// Any number that isn't `taken`.
fn number_besides(taken: &HashSet<u32>) -> u32 {
    loop {
        let (number, ..) = uuid::Uuid::new_v4().as_fields();
        if !taken.contains(&number) {
            return number;
        }
    }
}

/// `doc.cursors`, in as many frames as it takes. None if there's nothing in them: that would say
/// that somebody is there who doesn't show.
fn cursor_frames(
    doc_id: DocId,
    number: u64,
    cursors: &[DocCursorDto],
    gone: &[u32],
) -> Vec<EncodedFrame> {
    let mut cursors = cursors.chunks(CURSORS_AT_ONCE);
    let mut gone = gone.chunks(GONE_AT_ONCE);
    let next = || match (cursors.next(), gone.next()) {
        (None, None) => None,
        (cursors, gone) => Some(ServerFrame::DocCursors(DocCursors {
            doc_id,
            number,
            cursors: cursors.unwrap_or_default().to_vec(),
            gone: gone.unwrap_or_default().to_vec(),
        })),
    };
    std::iter::from_fn(next)
        .filter_map(|frame| encode(&frame))
        .collect()
}

/// `doc.edited`, without the names of `hidden`. One that's too long for a frame says only how far
/// the edits go.
fn edited(
    doc_id: DocId,
    number: u64,
    edits: &[DocEditedDto],
    hidden: &[UserId],
) -> Option<EncodedFrame> {
    let named = |edit: &DocEditedDto| DocEditedDto {
        user_id: edit.user_id.filter(|user| !hidden.contains(user)),
        ..edit.clone()
    };
    let frame = |edits| {
        encode(&ServerFrame::DocEdited(DocEdited {
            doc_id,
            number,
            edits,
        }))
    };
    let whole = frame(edits.iter().map(named).collect())?;
    match whole.len() > MAX_FRAME_BYTES {
        true => frame(Vec::new()),
        false => Some(whole),
    }
}

impl Hub {
    /// Have what's to be done after a while sent to `due`, which waits and calls
    /// [`Self::doc_due`].
    pub fn on_docs_due(&self, due: mpsc::UnboundedSender<DocsDue>) {
        *self.docs_due.lock().unwrap_or_else(|p| p.into_inner()) = Some(due);
    }

    pub(super) fn finish_docs(&self, out: DocsOut) {
        if !out.due.is_empty()
            && let Some(tx) = &*self.docs_due.lock().unwrap_or_else(|p| p.into_inner())
        {
            for due in out.due {
                let _ = tx.send(due);
            }
        }
        self.finish(out.stats, out.dead);
    }

    fn with_docs<R>(&self, change: impl FnOnce(&mut Inner, &mut DocsOut) -> R) -> R {
        let mut out = DocsOut::default();
        let done = change(&mut self.write(), &mut out);
        self.finish_docs(out);
        done
    }

    /// It's time for `due`.
    pub fn doc_due(&self, due: DocsDue) {
        let now = Instant::now();
        self.with_docs(|inner, out| match due.what {
            Due::Doc(id) => {
                if let Some(mut doc) = inner.docs.open.remove(&id) {
                    doc.due = false;
                    if doc.has_news() {
                        inner.tell_doc_now(id, &mut doc, now, out);
                    }
                    inner.docs.open.insert(id, doc);
                }
            }
            Due::List(workspace) => {
                if let Some(lists) = inner.docs.lists.get_mut(&workspace) {
                    lists.due = false;
                }
                inner.tell_lists(workspace, now, out);
            }
            Due::Away(device) => {
                let docs = inner.docs.open.iter();
                let gone: HashSet<DocId> = docs
                    .filter(|(_, doc)| {
                        let away = doc.devices.get(&device).and_then(|r| r.away);
                        away.is_some_and(|at| now.duration_since(at) >= due.after)
                    })
                    .map(|(id, _)| *id)
                    .collect();
                inner.close_docs(
                    |d, _, doc| d == device && gone.contains(&doc),
                    false,
                    now,
                    out,
                );
            }
        });
    }

    /// `conn` speaks `docs.live.v1`. Said right after it registers.
    pub fn speaks_docs(&self, conn: ConnId) {
        if let Some(entry) = self.write().conns.get_mut(&conn) {
            entry.speaks_docs = true;
        }
    }

    /// `opening`'s device has its doc open from now on, or still does. `number` is that of the
    /// doc's newest edit, held still by whoever calls.
    pub fn open_doc(&self, opening: Opening, number: u64) -> Result<DocCompany, DocRefused> {
        let now = Instant::now();
        self.with_docs(|inner, out| {
            let Opening {
                user,
                session,
                workspace,
                ..
            } = opening;
            if (inner.docs).is_stale(user, workspace, opening.asked)
                || inner.recently_revoked.contains_key(&session)
            {
                return Err(DocRefused::AskAgain);
            }
            let device = (user, session);
            let others = inner.docs.open.iter();
            let open =
                others.filter(|(id, d)| **id != opening.doc && d.devices.contains_key(&device));
            if open.count() >= MAX_OPEN {
                return Err(DocRefused::TooMany);
            }
            // Without a connection it isn't known how they show: not until it's there.
            let hides = (inner.by_user.contains_key(&user))
                .then(|| inner.status_of(user) == Status::Offline);
            let here = inner.doc_conns(device).next().is_some();
            let doc = inner
                .docs
                .open
                .entry(opening.doc)
                .or_insert_with(|| OpenDoc {
                    workspace,
                    devices: BTreeMap::new(),
                    came: 0,
                    number,
                    waiting: VecDeque::new(),
                    moved: HashSet::new(),
                    gone: Vec::new(),
                    people_changed: false,
                    told_at: None,
                    due: false,
                });
            if !doc.devices.contains_key(&device) {
                doc.came += 1;
                doc.people_changed = true;
            }
            let (came, taken) = (doc.came, doc.numbers());
            let reader = doc.devices.entry(device).or_insert_with(|| Reader {
                device: number_besides(&taken),
                came,
                since: number,
                may_change: opening.may_change,
                wrote: false,
                hides: true,
                cursor: None,
                away: None,
                told: None,
            });
            doc.people_changed |= reader.may_change != opening.may_change;
            reader.may_change = opening.may_change;
            reader.hides = hides.unwrap_or(reader.hides);
            // It didn't say that it's there: it has to connect, and open the doc again.
            reader.away = (!here).then_some(now);
            let own = reader.device;
            if !here {
                out.later(DOC_AWAY, Due::Away(device));
            }
            let Some(mut doc) = inner.docs.open.remove(&opening.doc) else {
                return Err(DocRefused::AskAgain);
            };
            let here = Here::new(&doc);
            let hidden = inner.hidden_in(&here, user);
            let company = DocCompany {
                device: own,
                people: doc.people(&here, user, &hidden),
                cursors: inner.doc_cursors(&doc, user, |d| d != own),
            };
            if let Some(reader) = doc.devices.get_mut(&device) {
                reader.told = Some(company.people.clone());
            }
            inner.docs.open.insert(opening.doc, doc);
            inner.tell_doc(opening.doc, now, out);
            Ok(company)
        })
    }

    /// `user`'s device `session` doesn't show `doc` any more. Fine if it didn't.
    pub fn close_doc(&self, user: UserId, session: SessionId, doc: DocId) {
        let now = Instant::now();
        self.with_docs(|inner, out| {
            let this = |device, _, id| device == (user, session) && id == doc;
            inner.close_docs(this, false, now, out);
        });
    }

    /// Whether the device has `doc` open and its person may change it.
    pub fn may_write(
        &self,
        user: UserId,
        session: SessionId,
        doc: DocId,
    ) -> Result<(), WriteRefused> {
        let inner = self.read();
        let doc = inner.docs.open.get(&doc);
        match doc.and_then(|doc| doc.devices.get(&(user, session))) {
            None => Err(WriteRefused::NotOpen),
            Some(reader) if !reader.may_change => Err(WriteRefused::ReadsOnly),
            Some(_) => Ok(()),
        }
    }

    /// The device has `doc` open, and was told every edit after this one.
    pub fn doc_told_since(&self, user: UserId, session: SessionId, doc: DocId) -> Option<u64> {
        let inner = self.read();
        let open = inner.docs.open.get(&doc)?;
        open.devices.get(&(user, session)).map(|r| r.since)
    }

    /// Whether the device has `doc` open and may ask for the edits after `after`. Whoever only
    /// reads gets none from before they opened it, which would say what was taken out of it.
    /// Someone who lost the right to change it goes on from where they opened it, as they were
    /// told all since: so their app learns which of their own letters were in time.
    pub fn may_read_after(&self, user: UserId, session: SessionId, doc: DocId, after: u64) -> bool {
        let inner = self.read();
        let open = inner.docs.open.get(&doc);
        let reader = open.and_then(|open| open.devices.get(&(user, session)));
        reader.is_some_and(|reader| reader.may_change || reader.since <= after)
    }

    /// `edit` is in `doc` now, right after the one told before. `from` is the device it came
    /// from, with where its cursor is, if it said so.
    pub fn doc_edited(
        &self,
        doc: DocId,
        edit: DocEditedDto,
        from: Option<(SessionId, Option<DocSelection>)>,
    ) {
        let now = Instant::now();
        self.with_docs(|inner, out| {
            let Some(open) = inner.docs.open.get_mut(&doc) else {
                return;
            };
            open.number = edit.number;
            let author = from
                .zip(edit.user_id)
                .map(|((s, at), user)| ((user, s), at));
            for (device, reader) in &mut open.devices {
                let own = author.filter(|(author, _)| author == device);
                if let Some(cursor) = &mut reader.cursor {
                    let stays = match own {
                        Some(_) => Stays::After,
                        None => Stays::Before,
                    };
                    *cursor = cursor.moved_past(&edit.edit, stays);
                }
                if let Some((_, at)) = own {
                    if !reader.wrote {
                        reader.wrote = true;
                        open.people_changed |= reader.hides;
                    }
                    reader.cursor = at.or(reader.cursor);
                    if reader.cursor.is_some() {
                        open.moved.insert(reader.device);
                    }
                }
            }
            open.waiting.push_back(edit);
            inner.tell_doc(doc, now, out);
        });
    }

    /// The device's cursor in `doc` is at `at`, in the text after the newest edit told.
    pub fn doc_cursor(&self, user: UserId, session: SessionId, doc: DocId, at: DocSelection) {
        let now = Instant::now();
        self.with_docs(|inner, out| {
            let Some(open) = inner.docs.open.get_mut(&doc) else {
                return;
            };
            let Some(reader) = open.devices.get_mut(&(user, session)) else {
                return;
            };
            if reader.cursor.replace(at) != Some(at) && reader.shown_cursor().is_some() {
                open.moved.insert(reader.device);
                inner.tell_doc(doc, now, out);
            }
        });
    }

    /// The docs that somebody has open.
    pub fn open_docs(&self) -> HashSet<DocId> {
        self.read().docs.open.keys().copied().collect()
    }

    /// Who has a doc open, of those `which` picks.
    pub fn doc_readers(&self, which: impl Fn(DocReader) -> bool) -> Vec<DocReader> {
        let inner = self.read();
        let docs = inner.docs.open.iter();
        let all: HashSet<DocReader> = docs
            .flat_map(|(id, doc)| {
                doc.devices.keys().map(|(user, _)| DocReader {
                    user: *user,
                    workspace: doc.workspace,
                    doc: *id,
                })
            })
            .filter(|reader| which(*reader))
            .collect();
        all.into_iter().collect()
    }

    /// Hold those `which` picks to `sees`: whoever it says may (`true`) or may not change a doc
    /// has it open still, and everyone else is taken out of it now. With `lists`, what's read
    /// in that workspace before this counts for nobody any more, and lists that changed are asked
    /// for again.
    pub fn hold_docs(
        &self,
        which: impl Fn(DocReader) -> bool,
        sees: &HashMap<DocReader, bool>,
        lists: Option<&DocListsNow>,
    ) {
        let now = Instant::now();
        self.with_docs(|inner, out| {
            if let Some(lists) = lists {
                inner.docs_changed(lists, out);
            }
            let reader = |(user, _): Device, workspace, doc| DocReader {
                user,
                workspace,
                doc,
            };
            let out_of = |device, workspace, doc| {
                let reader = reader(device, workspace, doc);
                which(reader) && !sees.contains_key(&reader)
            };
            inner.close_docs(out_of, true, now, out);
            let mut changed = Vec::new();
            for (id, doc) in &mut inner.docs.open {
                for (device, held) in &mut doc.devices {
                    let reader = reader(*device, doc.workspace, *id);
                    let may = sees.get(&reader).copied().filter(|_| which(reader));
                    if may.is_some_and(|may| may != held.may_change) {
                        let was_shown = held.shown_cursor().is_some();
                        held.may_change = !held.may_change;
                        doc.people_changed = true;
                        doc.moved.remove(&held.device);
                        match held.shown_cursor() {
                            Some(_) => drop(doc.moved.insert(held.device)),
                            None if was_shown => doc.gone.push((held.device, device.0)),
                            None => {}
                        }
                        changed.push(*id);
                    }
                }
            }
            for id in changed {
                inner.tell_doc(id, now, out);
            }
        });
    }

    /// What `users` may do changed, or what everyone in `workspace` may: what was found for one of
    /// them until now isn't taken any more ([`DocRefused::AskAgain`]). Those who have a doc open
    /// are held to it by [`Self::hold_docs`].
    pub fn docs_asked_before(&self, users: &[UserId], workspace: Option<WorkspaceId>) {
        let now = Instant::now();
        let docs = &mut self.write().docs;
        docs.forget_old(now);
        docs.lost.extend(users.iter().map(|user| (*user, now)));
        docs.changed.extend(workspace.map(|place| (place, now)));
    }

    /// What `users` see changed, or may have: they're out of every doc at once, and their devices
    /// open them again if they still may.
    pub fn docs_ask_again(&self, users: &[UserId]) {
        self.with_docs(|inner, out| inner.docs_lost(users, out));
    }

    /// The device shows `workspace`'s list of docs, of which its person sees `sees`, as asked
    /// after `asked`. False if that may have changed since.
    pub fn watch_docs(
        &self,
        (user, session): (UserId, SessionId),
        workspace: WorkspaceId,
        sees: HashSet<DocId>,
        asked: Instant,
    ) -> bool {
        let now = Instant::now();
        self.with_docs(|inner, out| {
            if inner.docs.is_stale(user, workspace, asked) {
                return false;
            }
            if inner.doc_conns((user, session)).next().is_none() {
                // It couldn't be told anything. It says so again once it's connected.
                return true;
            }
            let told = Vec::new();
            let lists = inner.docs.lists.entry(workspace).or_default();
            lists.devices.insert((user, session), Lister { sees, told });
            inner.list_changed(workspace, now, out);
            true
        })
    }

    /// The device doesn't show `workspace`'s list any more.
    pub fn unwatch_docs(&self, user: UserId, session: SessionId, workspace: WorkspaceId) {
        let mut inner = self.write();
        if let Some(lists) = inner.docs.lists.get_mut(&workspace) {
            lists.devices.remove(&(user, session));
            if lists.devices.is_empty() {
                inner.docs.lists.remove(&workspace);
            }
        }
    }

    /// There is a doc more: the lists of those who see it are asked for again.
    pub fn doc_added(&self, lists: &DocListsNow) {
        self.with_docs(|inner, out| inner.docs_changed(lists, out));
    }

    /// Who shows `workspace`'s list of docs.
    pub fn docs_listed_by(&self, workspace: WorkspaceId) -> HashSet<UserId> {
        let inner = self.read();
        let lists = inner.docs.lists.get(&workspace);
        let devices = lists.iter().flat_map(|lists| lists.devices.keys());
        devices.map(|(user, _)| *user).collect()
    }

    /// What's said about `doc` changed: whoever has it open asks again.
    pub fn doc_comments(&self, doc: DocId) {
        self.with_docs(|inner, out| {
            let devices = inner.docs.open.get(&doc).map(|open| open.devices.keys());
            let frame = ServerFrame::DocComments { doc_id: doc };
            for device in devices.into_iter().flatten() {
                inner.tell_device(*device, &frame, out);
            }
        });
    }

    /// Where `user` was mentioned in docs changed: every device of theirs that speaks
    /// `docs.live.v1` asks again.
    pub fn doc_mentions(&self, user: UserId) {
        let Some(text) = encode(&ServerFrame::DocMentions) else {
            return;
        };
        self.with_docs(|inner, out| {
            let conns = inner.by_user.get(&user).into_iter().flatten();
            let speaking =
                conns.filter(|(id, _)| inner.conns.get(id).is_some_and(|e| e.speaks_docs));
            out.sent(deliver(speaking, &text));
        });
    }

    /// Of `others`, those with a block between them and `viewer`.
    pub fn hidden_from(&self, viewer: UserId, others: HashSet<UserId>) -> HashSet<UserId> {
        let inner = self.read();
        let hidden = |other: &UserId| inner.blocks.hidden(viewer, *other);
        others.into_iter().filter(hidden).collect()
    }

    /// What `doc` says changed, and its title if there's a new one: told to those who show the
    /// list it's in and see it, and a new title to those who have it open.
    pub fn doc_changed(&self, workspace: WorkspaceId, doc: DocId, title: Option<String>) {
        self.with_docs(|inner, out| {
            let lists = inner.docs.lists.get(&workspace);
            let listing = lists.iter().flat_map(|lists| &lists.devices);
            let listing = listing.filter(|(_, lister)| lister.sees.contains(&doc));
            let mut devices: HashSet<Device> = listing.map(|(device, _)| *device).collect();
            if title.is_some()
                && let Some(open) = inner.docs.open.get(&doc)
            {
                devices.extend(open.devices.keys());
            }
            let frame = ServerFrame::DocChanged {
                workspace_id: workspace,
                doc_id: doc,
                title,
            };
            for device in devices {
                inner.tell_device(device, &frame, out);
            }
        });
    }
}
