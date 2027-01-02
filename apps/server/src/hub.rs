//! Post-commit fanout hub (ADR-0004).
//!
//! Maps channels to live gateway connections. Each connection has a bounded queue; a
//! connection whose queue is full is cancelled (it reconnects and resumes) instead of
//! slowing the publisher or other readers. Frames are encoded once and shared.
//!
//! It also knows who is connected, so it decides presence: what others see of a person
//! changes when their first device connects, their last one leaves, or they choose
//! another status or status sentence. Presence frames go only to connections that
//! negotiated `presence.v1`, and the sentence in them only to those that negotiated
//! `profile_extras.v1`.
//!
//! And it knows who is in which voice channel ([`voice`]), which calls in
//! conversations ring whom ([`calls`]), and between which two devices a one-to-one
//! call's signals travel ([`direct`]). And who sits at a game in which channel
//! ([`game_seats`]), and at which table ([`game_tables`]).

mod agent_doing;
mod asides;
mod blocks;
mod calls;
mod company;
mod direct;
mod docs;
mod doing;
mod friends;
mod game_seats;
mod game_tables;
mod moves;
mod places;
mod rooms;
mod some;
mod sounds;
mod terminals;
mod thrown;
mod turns;
mod typing;
mod voice;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use axum::extract::ws::Utf8Bytes;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use yapp_domain::{ChannelId, Presence, SessionId, Status, UserId};
use yapp_protocol::gateway::{PresenceEntry, ServerFrame};
use yapp_protocol::profile::StatusTextDto;

/// Identifies one gateway connection.
pub type ConnId = u64;

/// A frame serialized once and shared by every recipient.
pub type EncodedFrame = Utf8Bytes;

pub(crate) use agent_doing::is_of as is_agent_of;
pub use agent_doing::{AgentJob, AgentMaySay, AgentWord, AgentWordRefused};
pub use asides::{AsideRefused, TalkRefused};
pub use blocks::Blocks;
pub use calls::{CallEnded, RingRefused};
pub use company::{CompanyRefused, OnlySound};
pub use docs::{
    DOC_AWAY, DocCompany, DocListsNow, DocReader, DocRefused, DocsDue, Opening, WriteRefused,
};
pub use game_seats::{Asked, GameSeatRefused, HeldGameSeat, WantedTable};
pub use game_tables::TableSeat;
pub use moves::AccessMoved;
pub use places::{COME_WITHIN, EndedPlace, NoPlace, Placed, SENT_OUT_FOR, Speaker};
pub use sounds::{SoundPlayed, SoundRefused};
pub use terminals::{TerminalRefused, WatchRefused};
pub use thrown::ThrowRefused;
pub use voice::{
    Arrival, CameraRefused, JoinRefused, MoveRefused, PingReported, SeatChange, SeatChanges,
    SeatMove, SeatRights, VoiceUpdated,
};

/// Why the hub cancelled a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillReason {
    SlowConsumer,
    SessionRevoked,
    /// The user's workspaces or channels changed: the device refetches and reconnects.
    AccessChanged,
}

/// Per-connection kill switch with a reason, shared between hub and gateway task.
#[derive(Debug, Clone, Default)]
pub struct KillSwitch {
    token: CancellationToken,
    reason: Arc<AtomicU8>,
}

impl KillSwitch {
    pub fn new() -> Self {
        Self::default()
    }
    fn kill(&self, reason: KillReason) {
        let code = match reason {
            KillReason::SlowConsumer => 1,
            KillReason::SessionRevoked => 2,
            KillReason::AccessChanged => 3,
        };
        // First reason wins.
        let _ = self
            .reason
            .compare_exchange(0, code, Ordering::AcqRel, Ordering::Acquire);
        self.token.cancel();
    }
    pub fn is_killed(&self) -> bool {
        self.token.is_cancelled()
    }
    pub async fn killed(&self) -> KillReason {
        self.token.cancelled().await;
        match self.reason.load(Ordering::Acquire) {
            2 => KillReason::SessionRevoked,
            3 => KillReason::AccessChanged,
            _ => KillReason::SlowConsumer,
        }
    }
}

/// The newest status of each person that a connection was to be told of before its
/// snapshot was taken. When everyone connects at once, after a restart, each is told of all
/// the others while its own queue isn't emptied yet: queued, they would fill it, and the
/// connection would be ended as too slow, which is news for all the others again. At most
/// one entry for each person it shares something with.
type Held = HashMap<UserId, PresenceEntry>;

#[derive(Clone)]
struct Conn {
    tx: mpsc::Sender<EncodedFrame>,
    kill: KillSwitch,
    /// Negotiated `presence.v1`.
    presence: bool,
    /// Until it has had its `presence.snapshot`: see [`Held`].
    held: Arc<std::sync::Mutex<Option<Held>>>,
    /// Negotiated `voice.v1`.
    voice: bool,
    /// Negotiated `typing.v1`.
    typing: bool,
    /// Negotiated `directory.v1`.
    directory: bool,
    /// Negotiated `calls.v1`.
    calls: bool,
    /// Negotiated `threads.v1`.
    threads: bool,
    /// Negotiated `threads.follow.v1`.
    thread_follows: bool,
    /// Negotiated `forum.v1`.
    forums: bool,
    /// Negotiated `moderation.v1`.
    moderation: bool,
    /// Negotiated `reminders.v1`.
    reminders: bool,
    /// Negotiated `account.v1`.
    account: bool,
    /// Negotiated `profile_extras.v1`: told status sentences.
    profile_extras: bool,
    /// Negotiated `dm_requests.v1`.
    dm_requests: bool,
    /// Negotiated `voice.ping.v1`: told the round trips in its call.
    voice_pings: bool,
    /// Negotiated `friends.v1`.
    friends: bool,
    /// Negotiated `calls.direct.v1`: may be offered a direct call and sent its signals.
    direct_calls: bool,
    /// Negotiated `inbox.v1`.
    inbox: bool,
    /// Negotiated `passkeys.v1`.
    passkeys: bool,
    /// Negotiated `events.v1`.
    events: bool,
    /// Negotiated `panels.v1`.
    panels: bool,
    /// Negotiated `answer.later.v1`.
    later: bool,
    /// Negotiated `games.together.v1`.
    games_together: bool,
    /// Negotiated `games.score.v1` as well.
    games_score: bool,
    /// Negotiated `lines.live.v1`.
    live_lines: bool,
    /// Negotiated `voice.host.v1`: can say who moved it, and what it may send.
    voice_host: bool,
    /// Negotiated `soundboard.v1`: told the sounds played in its call, and of new ones.
    soundboard: bool,
    /// Negotiated `voice.react.v1`: told the reactions thrown in its call.
    thrown: bool,
    /// Negotiated `terminal.v1`: may share a terminal in its call, and watch one.
    terminals: bool,
    /// Negotiated `voice.company.v1`: says whose share it watches, and is told who does.
    company: bool,
    /// Negotiated `voice.aside.v1`: plays what is said aside to it, and nothing that isn't.
    asides: bool,
}

/// Which of a channel's connections a frame may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Everyone,
    /// Only connections that negotiated `threads.v1`: a frame carrying (or about) a reply
    /// that is only in a thread, which older apps must never see (ADR-0015).
    Threads,
    /// Only connections that negotiated `threads.follow.v1`: a `thread.state`, which an
    /// app that speaks threads but not follows doesn't know.
    ThreadFollows,
    /// Only connections that negotiated `threads.follow.v1` and `forum.v1`: a
    /// `thread.state` about a forum post, which an app without forums can't open.
    ForumFollows,
    /// Only connections that negotiated `moderation.v1`: a `reports.changed`.
    Moderation,
    /// Only connections that negotiated `reminders.v1`: `reminders.changed`.
    Reminders,
    /// Only connections that negotiated `account.v1`: `account.export` and
    /// `recovery.code_made`.
    Account,
    /// Only connections that negotiated `dm_requests.v1`: `dm_requests.changed`.
    DmRequests,
    /// Only connections that negotiated `friends.v1`: `friends.changed`.
    Friends,
    /// Only connections that negotiated `inbox.v1`: `inbox.changed`.
    Inbox,
    /// Only connections that negotiated `soundboard.v1`: `sounds.changed`.
    Soundboard,
    /// Only connections that negotiated `passkeys.v1`: `passkeys.changed`.
    Passkeys,
    /// Only connections that negotiated `events.v1`: `event.changed` and `events.changed`.
    Events,
    /// Only connections that negotiated `panels.v1`: `panels.changed` and `panel.changed`.
    Panels,
    /// Only connections that negotiated `answer.later.v1`: `interaction.waiting`.
    Later,
    /// Only connections that negotiated `lines.live.v1`: `panel.lines` and `panel.watching`.
    LiveLines,
}

impl Audience {
    /// Who may get a frame about `message`.
    pub fn of(message: &yapp_protocol::http::MessageDto) -> Audience {
        match message.seq {
            Some(_) => Audience::Everyone,
            None => Audience::Threads,
        }
    }

    fn admits(self, conn: &Conn) -> bool {
        match self {
            Audience::Everyone => true,
            Audience::Threads => conn.threads,
            Audience::ThreadFollows => conn.thread_follows,
            Audience::ForumFollows => conn.thread_follows && conn.forums,
            Audience::Moderation => conn.moderation,
            Audience::Reminders => conn.reminders,
            Audience::Account => conn.account,
            Audience::DmRequests => conn.dm_requests,
            Audience::Friends => conn.friends,
            Audience::Inbox => conn.inbox,
            Audience::Soundboard => conn.soundboard,
            Audience::Passkeys => conn.passkeys,
            Audience::Events => conn.events,
            Audience::Panels => conn.panels,
            Audience::Later => conn.later,
            Audience::LiveLines => conn.live_lines,
        }
    }
}

/// A gateway connection joining the hub.
pub struct Registration {
    pub conn: ConnId,
    pub user: UserId,
    pub session: SessionId,
    /// The user's readable channels, as read at `channels_as_of`.
    pub channels: Vec<ChannelId>,
    /// When the channels and the blocks were read (taken before reading either).
    pub channels_as_of: Instant,
    pub tx: mpsc::Sender<EncodedFrame>,
    pub kill: KillSwitch,
    /// The status and sentence the user chose, as stored, and the change counter it was
    /// read at.
    pub chosen: Chosen,
    pub presence_rev: i64,
    /// The blocks the user is party to, either way; kept from their first connection
    /// until their last goes, and changed by [`Hub::block_changed`] meanwhile.
    pub blocks: Blocks,
    /// The client negotiated `presence.v1`.
    pub wants_presence: bool,
    /// The client negotiated `voice.v1`.
    pub wants_voice: bool,
    pub wants_typing: bool,
    pub wants_directory: bool,
    pub wants_calls: bool,
    pub wants_threads: bool,
    pub wants_thread_follows: bool,
    pub wants_forums: bool,
    pub wants_moderation: bool,
    pub wants_reminders: bool,
    pub wants_account: bool,
    pub wants_profile_extras: bool,
    pub wants_dm_requests: bool,
    pub wants_voice_pings: bool,
    pub wants_friends: bool,
    pub wants_direct_calls: bool,
    pub wants_inbox: bool,
    pub wants_voice_host: bool,
    pub wants_soundboard: bool,
    pub wants_thrown: bool,
    pub wants_terminals: bool,
    pub wants_company: bool,
    pub wants_asides: bool,
    pub wants_passkeys: bool,
    pub wants_events: bool,
    pub wants_panels: bool,
    pub wants_later: bool,
    pub wants_games_together: bool,
    pub wants_games_score: bool,
    pub wants_live_lines: bool,
}

/// What someone chose to show: a status, and maybe a sentence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    pub presence: Presence,
    pub status_text: Option<StatusTextDto>,
}

impl From<Presence> for Chosen {
    /// A status with no sentence.
    fn from(presence: Presence) -> Self {
        Self {
            presence,
            status_text: None,
        }
    }
}

/// What others are shown of someone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Shown {
    status: Status,
    /// Only while they show as connected, and until its end.
    status_text: Option<StatusTextDto>,
}

impl Shown {
    fn entry(&self, user: UserId, with_text: bool, now: OffsetDateTime) -> PresenceEntry {
        PresenceEntry {
            user_id: user,
            status: self.status,
            status_text: self
                .status_text
                .clone()
                .filter(|t| with_text && t.shows_at(now)),
        }
    }
}

struct ConnEntry {
    user: UserId,
    session: SessionId,
    channels: Vec<ChannelId>,
    kill: KillSwitch,
    /// It was told who shares what in voice, or never will be: before that its app may still
    /// receive a share that ended while it was away.
    knows_voice: bool,
    /// Negotiated `docs.live.v1` ([`Hub::speaks_docs`]).
    speaks_docs: bool,
    /// Held so the connection's queue stays open even with no channel subscriptions.
    _tx: mpsc::Sender<EncodedFrame>,
}

#[derive(Default)]
struct Inner {
    by_channel: HashMap<ChannelId, HashMap<ConnId, Conn>>,
    /// Each user's connections (their devices), for frames only they should get.
    by_user: HashMap<UserId, HashMap<ConnId, Conn>>,
    conns: HashMap<ConnId, ConnEntry>,
    /// Sessions revoked recently. A connection that authenticated just before its
    /// session was revoked, but registers just after, is killed on register.
    recently_revoked: HashMap<SessionId, Instant>,
    /// When each user's access last changed, for the same window: a connection whose
    /// channel list was read before the change, but registers after it, resyncs.
    access_changed: HashMap<UserId, Instant>,
    /// When each user last lost access (or might have), for the same window: a grant
    /// read before a loss must not subscribe after it ([`Hub::access_grew`]).
    access_lost: HashMap<UserId, Instant>,
    /// The status each connected user chose, with its change counter: an older value
    /// (read by a device that was connecting while the choice changed) never wins.
    chosen: HashMap<UserId, (Chosen, i64)>,
    /// What others were last told of each user; missing means offline.
    shown: HashMap<UserId, Shown>,
    /// The blocks of everyone connected: no presence passes between a blocked pair.
    blocks: blocks::Held,
    /// The friendships begun or ended in the last minute, to correct watcher lists.
    friends: friends::Recent,
    /// Connected sessions (devices) whose person has left them alone. Someone who
    /// chose Online shows as idle when every device they have connected is idle.
    idle: HashSet<SessionId>,
    /// Who is in which voice channel.
    seats: voice::Seats,
    /// Who sits at a game in which channel.
    game_seats: game_seats::GameSeats,
    /// The calls going on in conversations, and whom they ring.
    calls: calls::Calls,
    /// Since when each temporary room has been empty.
    rooms: rooms::Rooms,
    /// What was played in each voice room in the last minute.
    sounds_played: sounds::Played,
    /// Who has a doc open, and who shows a list of docs.
    docs: docs::Docs,
    /// What people are doing, for their friends.
    doings: doing::Doings,
    /// What agents do for their jobs, for those who may read those.
    agent_doings: agent_doing::AgentDoings,
}

impl Inner {
    /// Tell `to`'s presence connections how `user` shows to them: as offline if
    /// `hidden`, otherwise as `user` shows now (the sentence only to those that
    /// negotiated `profile_extras.v1`). Nothing is said of someone shown offline anyway.
    fn show_to(
        &self,
        user: UserId,
        to: UserId,
        hidden: bool,
        at: OffsetDateTime,
    ) -> (PublishStats, Vec<ConnId>) {
        let Some(shown) = self.shown.get(&user) else {
            return Default::default();
        };
        let entry = |with_text| {
            if hidden {
                PresenceEntry {
                    user_id: user,
                    status: Status::Offline,
                    status_text: None,
                }
            } else {
                shown.entry(user, with_text, at)
            }
        };
        let conns = || {
            self.by_user
                .get(&to)
                .into_iter()
                .flatten()
                .filter(|(_, c)| c.presence)
        };
        let with = tell_presence(conns().filter(|(_, c)| c.profile_extras), entry(true));
        let without = tell_presence(conns().filter(|(_, c)| !c.profile_extras), entry(false));
        merge(with, without)
    }

    /// [`Hub::statuses`].
    fn statuses(
        &self,
        viewer: UserId,
        watchers: &Watchers,
        with_text: bool,
        now: OffsetDateTime,
    ) -> Vec<PresenceEntry> {
        self.friends
            .correct(viewer, watchers)
            .iter()
            .filter(|u| !self.blocks.hidden(viewer, **u))
            .filter_map(|u| self.shown.get(u).map(|s| s.entry(*u, with_text, now)))
            .collect()
    }

    /// What others should see of `user` at `now`.
    fn shown_of(&self, user: UserId, now: OffsetDateTime) -> Shown {
        let chosen = self.chosen.get(&user).map(|(c, _)| c);
        let status = self.status_of(user);
        let status_text = chosen
            .and_then(|c| c.status_text.clone())
            .filter(|t| status != Status::Offline && t.shows_at(now));
        Shown {
            status,
            status_text,
        }
    }

    /// The status others should see of `user` now.
    fn status_of(&self, user: UserId) -> Status {
        let conns = self.by_user.get(&user);
        let chosen = self
            .chosen
            .get(&user)
            .map(|(c, _)| c.presence)
            .unwrap_or_default();
        let shown = chosen.shown(conns.is_some());
        let all_idle = conns.is_some_and(|conns| {
            conns.keys().all(|id| {
                self.conns
                    .get(id)
                    .is_some_and(|e| self.idle.contains(&e.session))
            })
        });
        if shown == Status::Online && all_idle {
            Status::Idle
        } else {
            shown
        }
    }

    /// Whether `session` still has a connection.
    fn session_connected(&self, user: UserId, session: SessionId) -> bool {
        self.by_user.get(&user).is_some_and(|conns| {
            conns
                .keys()
                .any(|id| self.conns.get(id).is_some_and(|e| e.session == session))
        })
    }

    /// Record `chosen` unless what's held is as new or newer.
    fn choose(&mut self, user: UserId, chosen: Chosen, rev: i64) {
        let held = self.chosen.entry(user).or_insert((chosen.clone(), rev));
        if rev > held.1 {
            *held = (chosen, rev);
        }
    }
}

/// How long a revocation is remembered for the authenticate→register window.
const REVOCATION_MEMORY: Duration = Duration::from_secs(60);

/// Who shares something with someone, as read from the database
/// ([`crate::presence::watchers`]). A list read just before a friendship began or
/// ended is stale; the hub corrects it as it sends, from the changes it heard of since
/// `read_at`.
#[derive(Debug, Clone)]
pub struct Watchers {
    pub users: Vec<UserId>,
    /// Taken before the read began.
    pub read_at: Instant,
}

impl Watchers {
    /// `users`, as read just now.
    pub fn now(users: Vec<UserId>) -> Self {
        Self {
            users,
            read_at: Instant::now(),
        }
    }
}

/// Delivery counters returned by [`Hub::publish`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PublishStats {
    pub delivered: usize,
    pub killed_slow: usize,
}

pub struct Hub {
    queue_capacity: usize,
    next_id: AtomicU64,
    inner: RwLock<Inner>,
    /// See [`Hub::rights_turn`].
    next_rights_turn: AtomicU64,
    /// See [`Hub::terminal_turn`].
    next_terminal_turn: AtomicU64,
    /// See [`Hub::request_turn`].
    next_turn_of_requests: AtomicU64,
    /// See [`Hub::game_turn`].
    next_game_turn: AtomicU64,
    /// Told of every voice seat the media server must follow, when someone listens.
    seat_changes: std::sync::Mutex<Option<SeatChanges>>,
    /// Told of every call in a conversation that ends, when someone listens.
    call_ends: std::sync::Mutex<Option<mpsc::UnboundedSender<CallEnded>>>,
    /// Told of everyone whose channels may have changed, when someone listens.
    access_moves: std::sync::Mutex<Option<mpsc::UnboundedSender<AccessMoved>>>,
    /// Told what's to be told of docs after a while, when someone listens.
    docs_due: std::sync::Mutex<Option<mpsc::UnboundedSender<DocsDue>>>,
    /// What bots hear of voice rooms.
    for_bots: places::ForBots,
}

impl Hub {
    pub fn new(queue_capacity: usize) -> Self {
        Self {
            queue_capacity: queue_capacity.max(1),
            next_id: AtomicU64::new(1),
            inner: RwLock::new(Inner::default()),
            next_rights_turn: AtomicU64::new(1),
            next_terminal_turn: AtomicU64::new(1),
            next_turn_of_requests: AtomicU64::new(1),
            next_game_turn: AtomicU64::new(1),
            seat_changes: Default::default(),
            call_ends: Default::default(),
            access_moves: Default::default(),
            docs_due: Default::default(),
            for_bots: Default::default(),
        }
    }

    /// Capacity to use for each connection's queue.
    pub fn queue_capacity(&self) -> usize {
        self.queue_capacity
    }

    pub fn next_conn_id(&self) -> ConnId {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Subscribe a connection to its user's readable channels and frames.
    pub fn register(&self, r: Registration) {
        let Registration {
            conn,
            user,
            session,
            channels,
            channels_as_of,
            tx,
            kill,
            chosen,
            presence_rev,
            blocks,
            wants_presence,
            wants_voice,
            wants_typing,
            wants_directory,
            wants_calls,
            wants_threads,
            wants_thread_follows,
            wants_forums,
            wants_moderation,
            wants_reminders,
            wants_account,
            wants_profile_extras,
            wants_dm_requests,
            wants_voice_pings,
            wants_friends,
            wants_direct_calls,
            wants_inbox,
            wants_voice_host,
            wants_soundboard,
            wants_thrown,
            wants_terminals,
            wants_company,
            wants_asides,
            wants_passkeys,
            wants_events,
            wants_panels,
            wants_later,
            wants_games_together,
            wants_games_score,
            wants_live_lines,
        } = r;
        let handle = Conn {
            tx: tx.clone(),
            kill: kill.clone(),
            presence: wants_presence,
            held: Arc::new(std::sync::Mutex::new(Some(Held::new()))),
            voice: wants_voice,
            typing: wants_typing,
            directory: wants_directory,
            calls: wants_calls,
            threads: wants_threads,
            thread_follows: wants_thread_follows,
            forums: wants_forums,
            moderation: wants_moderation,
            reminders: wants_reminders,
            account: wants_account,
            profile_extras: wants_profile_extras,
            dm_requests: wants_dm_requests,
            voice_pings: wants_voice_pings,
            friends: wants_friends,
            direct_calls: wants_direct_calls,
            inbox: wants_inbox,
            voice_host: wants_voice_host,
            soundboard: wants_soundboard,
            thrown: wants_thrown,
            terminals: wants_terminals,
            company: wants_company,
            asides: wants_asides,
            passkeys: wants_passkeys,
            events: wants_events,
            panels: wants_panels,
            later: wants_later,
            games_together: wants_games_together,
            games_score: wants_games_together && wants_games_score,
            live_lines: wants_live_lines,
        };
        let mut out = voice::Outbox::default();
        let mut dead = Vec::new();
        let mut inner = self.write();
        if inner.recently_revoked.contains_key(&session) {
            kill.kill(KillReason::SessionRevoked);
        }
        if inner
            .access_changed
            .get(&user)
            .is_some_and(|at| *at >= channels_as_of)
        {
            kill.kill(KillReason::AccessChanged);
        }
        for ch in &channels {
            inner
                .by_channel
                .entry(*ch)
                .or_default()
                .insert(conn, handle.clone());
        }
        if !inner.by_user.contains_key(&user) {
            inner.blocks.connected(user, blocks, channels_as_of);
        }
        inner
            .by_user
            .entry(user)
            .or_default()
            .insert(conn, handle.clone());
        inner.choose(user, chosen, presence_rev);
        // It starts with nothing, whatever its connection before this one said.
        inner.end_doing(user, Some(session), &mut dead);
        inner.hold_doing(user, &mut dead);
        inner.voice_reconnected(user, session, self.request_turn(), &mut out);
        if wants_games_together {
            inner.game_device_back(user, session);
        }
        inner.conns.insert(
            conn,
            ConnEntry {
                user,
                session,
                channels,
                kill,
                knows_voice: !wants_voice,
                speaks_docs: false,
                _tx: tx,
            },
        );
        // Someone's device may be back with an app that doesn't know side talk.
        inner.hold_asides(&mut out);
        // Nor one that says what it watches; and what it shared went with the connection.
        inner.hold_audiences(&mut out);
        drop(inner);
        self.finish_voice(out);
        self.finish(PublishStats::default(), dead);
    }

    /// `conn` was sent who is in voice and who shares.
    pub fn knows_voice(&self, conn: ConnId) {
        let mut out = voice::Outbox::default();
        {
            let mut inner = self.write();
            let Some(entry) = inner.conns.get_mut(&conn) else {
                return;
            };
            entry.knows_voice = true;
            inner.hold_audiences(&mut out);
        }
        self.finish_voice(out);
    }

    pub fn unregister(&self, conn: ConnId) {
        let mut out = voice::Outbox::default();
        let mut docs = docs::DocsOut::default();
        let mut dead = Vec::new();
        let mut inner = self.write();
        if let Some(entry) = inner.conns.remove(&conn) {
            if let Some(conns) = inner.by_user.get_mut(&entry.user) {
                conns.remove(&conn);
                if conns.is_empty() {
                    inner.by_user.remove(&entry.user);
                    inner.chosen.remove(&entry.user);
                    inner.blocks.disconnected(entry.user);
                    inner.game_seats.forget_person(entry.user);
                }
            }
            // A device that reconnects starts out active; it says again if it's idle.
            if !inner.session_connected(entry.user, entry.session) {
                inner.idle.remove(&entry.session);
                inner.game_seats.forget_device(entry.session);
            }
            for ch in entry.channels {
                if let Some(conns) = inner.by_channel.get_mut(&ch) {
                    conns.remove(&conn);
                    if conns.is_empty() {
                        inner.by_channel.remove(&ch);
                    }
                }
            }
            inner.docs_disconnected((entry.user, entry.session), &mut docs);
            inner.doing_disconnected(conn, (entry.user, entry.session), &mut dead);
            inner.agent_doings_disconnected(conn);
            // A device that can't be told who watches its terminal doesn't share one, and
            // one that can't be told it's over doesn't watch.
            inner.hold_company(&mut out);
        }
        drop(inner);
        self.finish_voice(out);
        self.finish_docs(docs);
        self.finish(PublishStats::default(), dead);
    }

    /// Encode `frame` once and offer it to every connection subscribed to `channel`.
    pub fn publish(&self, channel: ChannelId, frame: &ServerFrame) -> PublishStats {
        self.publish_to(channel, frame, Audience::Everyone)
    }

    /// [`Hub::publish`] to those of `channel`'s connections `audience` admits.
    pub fn publish_to(
        &self,
        channel: ChannelId,
        frame: &ServerFrame,
        audience: Audience,
    ) -> PublishStats {
        let Some(text) = encode(frame) else {
            return PublishStats::default();
        };
        let (stats, dead) = {
            let inner = self.read();
            let Some(conns) = inner.by_channel.get(&channel) else {
                return PublishStats::default();
            };
            deliver(conns.iter().filter(|(_, c)| audience.admits(c)), &text)
        };
        self.finish(stats, dead)
    }

    /// Encode `frame` once and offer it to every connection of `user` (their devices).
    pub fn send_to_user(&self, user: UserId, frame: &ServerFrame) -> PublishStats {
        self.send_to_user_as(user, frame, Audience::Everyone)
    }

    /// [`Hub::send_to_user`] to each of `user`'s `sharers` (corrected as in
    /// [`Hub::announce_presence`], blocks or not) and to `user`: what follows a change
    /// to who they are, their name or picture.
    pub fn send_to_sharers(
        &self,
        user: UserId,
        sharers: &Watchers,
        frame: &ServerFrame,
    ) -> PublishStats {
        let Some(text) = encode(frame) else {
            return PublishStats::default();
        };
        let (stats, dead) = {
            let inner = self.read();
            let sharers = inner.friends.correct(user, sharers);
            let conns = sharers
                .iter()
                .filter(|s| **s != user)
                .chain([&user])
                .filter_map(|s| inner.by_user.get(s))
                .flatten();
            deliver(conns, &text)
        };
        self.finish(stats, dead)
    }

    /// [`Hub::send_to_user`] to those of `user`'s connections `audience` admits.
    pub fn send_to_user_as(
        &self,
        user: UserId,
        frame: &ServerFrame,
        audience: Audience,
    ) -> PublishStats {
        let Some(text) = encode(frame) else {
            return PublishStats::default();
        };
        let (stats, dead) = {
            let inner = self.read();
            let Some(conns) = inner.by_user.get(&user) else {
                return PublishStats::default();
            };
            deliver(conns.iter().filter(|(_, c)| audience.admits(c)), &text)
        };
        self.finish(stats, dead)
    }

    /// [`Hub::send_to_user`] with several frames, in order and to the same connections: none that
    /// is made meanwhile gets only the later ones.
    pub fn send_all_to_user(&self, user: UserId, frames: &[ServerFrame]) -> PublishStats {
        let texts: Vec<EncodedFrame> = frames.iter().filter_map(encode).collect();
        let (stats, dead) = {
            let inner = self.read();
            let Some(conns) = inner.by_user.get(&user) else {
                return PublishStats::default();
            };
            let sent = texts.iter().map(|text| deliver(conns.iter(), text));
            sent.reduce(merge).unwrap_or_default()
        };
        self.finish(stats, dead)
    }

    /// `user` chose `chosen` (change counter `rev`). Kept while they are connected;
    /// ignored if a newer choice is already held. A device that connects later reads
    /// the stored choice itself. What they do ends here if friends may no longer see it.
    pub fn set_presence(&self, user: UserId, chosen: Chosen, rev: i64) {
        let mut dead = Vec::new();
        {
            let mut inner = self.write();
            if inner.by_user.contains_key(&user) {
                inner.choose(user, chosen, rev);
                inner.hold_doing(user, &mut dead);
            }
        }
        self.finish(PublishStats::default(), dead);
    }

    /// Record whether `session`'s person has left it alone (only while it's connected:
    /// a device starts out active each time it connects).
    pub fn set_idle(&self, user: UserId, session: SessionId, idle: bool) {
        let mut inner = self.write();
        if !inner.session_connected(user, session) {
            return;
        }
        if idle {
            inner.idle.insert(session);
        } else {
            inner.idle.remove(&session);
        }
    }

    /// Tell `user`'s connections that negotiated presence what they chose (the
    /// sentence only to those that negotiated `profile_extras.v1`).
    pub fn send_presence_set(&self, user: UserId, chosen: &Chosen) -> PublishStats {
        let now = OffsetDateTime::now_utc();
        let full = ServerFrame::PresenceSet {
            presence: chosen.presence,
            status_text: chosen.status_text.clone().filter(|t| t.shows_at(now)),
        };
        let bare = ServerFrame::PresenceSet {
            presence: chosen.presence,
            status_text: None,
        };
        let (Some(full), Some(bare)) = (encode(&full), encode(&bare)) else {
            return PublishStats::default();
        };
        let (stats, dead) = {
            let inner = self.read();
            let conns = || inner.by_user.get(&user).into_iter().flatten();
            let with = deliver(
                conns().filter(|(_, c)| c.presence && c.profile_extras),
                &full,
            );
            let without = deliver(
                conns().filter(|(_, c)| c.presence && !c.profile_extras),
                &bare,
            );
            merge(with, without)
        };
        self.finish(stats, dead)
    }

    /// If what others see of `user` changed since they were last told, tell `watchers`
    /// (the people who share something with `user`), as the hub holds them now: less
    /// anyone with a block between them, and corrected for friendships begun or ended
    /// since the list was read. Deciding and queueing happen under one lock, so two
    /// changes racing are delivered in the order they were decided.
    ///
    /// Connections that negotiated `profile_extras.v1` are told the sentence too; the
    /// others hear only of a changed status.
    pub fn announce_presence(&self, user: UserId, watchers: &Watchers) -> PublishStats {
        let at = OffsetDateTime::now_utc();
        let mut docs = docs::DocsOut::default();
        let (stats, dead) = {
            let mut inner = self.write();
            let now = inner.shown_of(user, at);
            let before = inner.shown.get(&user).cloned().unwrap_or_default();
            if now == before {
                return PublishStats::default();
            }
            let status_changed = now.status != before.status;
            let (full, bare) = (now.entry(user, true, at), now.entry(user, false, at));
            match now.status {
                Status::Offline => inner.shown.remove(&user),
                _ => inner.shown.insert(user, now),
            };
            if status_changed {
                inner.docs_shown_changed(&[user], &mut docs);
            }
            let watchers = inner.friends.correct(user, watchers);
            let conns = || {
                watchers
                    .iter()
                    .filter(|w| **w != user && !inner.blocks.hidden(user, **w))
                    .filter_map(|w| inner.by_user.get(w))
                    .flatten()
                    .filter(|(_, c)| c.presence)
            };
            let with = tell_presence(conns().filter(|(_, c)| c.profile_extras), full);
            let without = if status_changed {
                tell_presence(conns().filter(|(_, c)| !c.profile_extras), bare)
            } else {
                Default::default()
            };
            merge(with, without)
        };
        self.finish_docs(docs);
        self.finish(stats, dead)
    }

    /// Who among `viewer`'s watchers (whose presence they see) `viewer` currently sees
    /// as connected, and how: no one with a block between them, and the list corrected
    /// as in [`Hub::announce_presence`]. With their sentences when `with_text` (a
    /// connection that negotiated `profile_extras.v1`).
    pub fn statuses(
        &self,
        viewer: UserId,
        watchers: &Watchers,
        with_text: bool,
    ) -> Vec<PresenceEntry> {
        let now = OffsetDateTime::now_utc();
        self.read().statuses(viewer, watchers, with_text, now)
    }

    /// [`Hub::statuses`] for `conn`'s `presence.snapshot`. From here on, what changes is
    /// queued behind it. What `conn` was to be told before is in it: as people show now,
    /// and as it was last told of anyone who isn't on `watchers`, which may have been read
    /// before they came to share something.
    pub fn snapshot(
        &self,
        conn: ConnId,
        viewer: UserId,
        watchers: &Watchers,
        with_text: bool,
    ) -> Vec<PresenceEntry> {
        let now = OffsetDateTime::now_utc();
        // Presence changes only under the write lock, so none falls between the two.
        let inner = self.read();
        let mut statuses = inner.statuses(viewer, watchers, with_text, now);
        let held = (inner.by_user.get(&viewer))
            .and_then(|conns| conns.get(&conn))
            .and_then(|c| c.held.lock().unwrap_or_else(|p| p.into_inner()).take());
        let listed = inner.friends.correct(viewer, watchers);
        statuses.extend(held.into_iter().flatten().filter_map(|(user, entry)| {
            (entry.status != Status::Offline && !listed.contains(&user)).then_some(entry)
        }));
        statuses
    }

    /// Offer `text`, as it is, to every connection of `user`: how a test plays a newer
    /// server sending what this build doesn't know.
    #[cfg(feature = "testing")]
    pub fn send_raw_to_user(&self, user: UserId, text: &str) -> PublishStats {
        let text = EncodedFrame::from(text.to_owned());
        let (stats, dead) = {
            let inner = self.read();
            let Some(conns) = inner.by_user.get(&user) else {
                return PublishStats::default();
            };
            deliver(conns.iter(), &text)
        };
        self.finish(stats, dead)
    }

    /// Drop the connections a delivery found dead or slow.
    fn finish(&self, stats: PublishStats, dead: Vec<ConnId>) -> PublishStats {
        for id in dead {
            self.unregister(id);
        }
        if stats.killed_slow > 0 {
            tracing::info!(killed = stats.killed_slow, "evicted slow gateway consumers");
        }
        stats
    }

    /// Whose connections are open.
    pub fn open_sessions(&self) -> Vec<SessionId> {
        self.read().conns.values().map(|c| c.session).collect()
    }

    /// Close every connection authenticated with `session`, including connections that
    /// register within the next minute (authenticate→register race).
    pub fn revoke_session(&self, session: SessionId) {
        let now = Instant::now();
        let mut docs = docs::DocsOut::default();
        let mut dead = Vec::new();
        {
            let mut inner = self.write();
            inner
                .recently_revoked
                .retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
            inner.recently_revoked.insert(session, now);
            for entry in inner.conns.values() {
                if entry.session == session {
                    entry.kill.kill(KillReason::SessionRevoked);
                }
            }
            inner.docs_signed_out(session, &mut docs);
            inner.doing_signed_out(session, &mut dead);
        }
        self.finish_docs(docs);
        self.finish(PublishStats::default(), dead);
        // A signed-out device leaves voice, and a game, now: not after the grace period.
        self.unseat_session(session);
        self.end_games_of(session);
    }

    /// The workspaces or channels `users` can see changed: their devices refetch them and
    /// reconnect, which also updates what they are subscribed to.
    pub fn access_changed(&self, users: &[UserId]) {
        self.access_moved(users, None);
        let now = Instant::now();
        let mut inner = self.write();
        inner
            .access_changed
            .retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
        inner
            .access_lost
            .retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
        for user in users {
            inner.access_changed.insert(*user, now);
            inner.access_lost.insert(*user, now);
        }
        for entry in inner.conns.values() {
            if users.contains(&entry.user) {
                entry.kill.kill(KillReason::AccessChanged);
            }
        }
        let mut docs = docs::DocsOut::default();
        inner.docs_lost(users, &mut docs);
        drop(inner);
        self.finish_docs(docs);
    }

    /// What `users` can read grew by `gained` (or only their role changed, with nothing
    /// gained), as of `as_of`, taken before the change was made: their connections that
    /// negotiated `directory.v1` are subscribed to the gained channels and told to
    /// refetch their channel list; others are closed to resync, as for any change. So
    /// are all of a user's connections if they lost access since `as_of` (a removal
    /// that reached the hub first must win). A connection that read its channel list
    /// before this but registers after it resyncs too.
    pub fn access_grew(&self, users: &[UserId], gained: &[ChannelId], as_of: Instant) {
        let now = Instant::now();
        let Some(frame) = encode(&ServerFrame::DirectoryChanged) else {
            return self.access_changed(users);
        };
        self.access_moved(users, Some(gained));
        let mut inner = self.write();
        inner
            .access_changed
            .retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
        for user in users {
            inner.access_changed.insert(*user, now);
        }
        let mut told = Vec::new();
        for user in users {
            let Some(conns) = inner.by_user.get(user) else {
                continue;
            };
            let lost_since = inner.access_lost.get(user).is_some_and(|at| *at >= as_of);
            for (id, conn) in conns {
                if conn.directory && !lost_since {
                    told.push((*id, conn.clone()));
                } else {
                    conn.kill.kill(KillReason::AccessChanged);
                }
            }
        }
        let mut came = Vec::new();
        for (id, conn) in &told {
            let Some(entry) = inner.conns.get_mut(id) else {
                continue;
            };
            let new: Vec<ChannelId> = gained
                .iter()
                .filter(|ch| !entry.channels.contains(ch))
                .copied()
                .collect();
            entry.channels.extend(&new);
            for ch in &new {
                inner
                    .by_channel
                    .entry(*ch)
                    .or_default()
                    .insert(*id, conn.clone());
            }
            came.push(((id, conn), new));
        }
        let (_, mut dead) = deliver(told.iter().map(|(id, conn)| (id, conn)), &frame);
        for (conn, new) in came {
            inner.show_gained_agent_doings(conn, &new, &mut dead);
        }
        let mut out = voice::Outbox::default();
        inner.show_gained_games(told.iter().map(|(id, conn)| (id, conn)), gained, &mut out);
        drop(inner);
        for id in dead {
            self.unregister(id);
        }
        self.finish_voice(out);
    }

    /// Something in `users`' channel lists changed that isn't access (a topic, a mute):
    /// their connections that negotiated `directory.v1` are told to refetch. Others
    /// stay open and see it on their next resync.
    pub fn directory_changed(&self, users: &[UserId]) {
        let Some(frame) = encode(&ServerFrame::DirectoryChanged) else {
            return;
        };
        let inner = self.read();
        let told = users
            .iter()
            .filter_map(|user| inner.by_user.get(user))
            .flatten()
            .filter(|(_, conn)| conn.directory);
        let (_, dead) = deliver(told, &frame);
        drop(inner);
        for id in dead {
            self.unregister(id);
        }
    }

    /// Number of registered connections (diagnostics and tests).
    pub fn connection_count(&self) -> usize {
        self.read().conns.len()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(|p| p.into_inner())
    }
}

fn encode(frame: &ServerFrame) -> Option<EncodedFrame> {
    match serde_json::to_string(frame) {
        Ok(t) => Some(EncodedFrame::from(t)),
        Err(e) => {
            tracing::error!(error = %e, "failed to encode frame");
            None
        }
    }
}

/// Two deliveries' counts and dead connections, together.
fn merge(
    (a, mut a_dead): (PublishStats, Vec<ConnId>),
    (b, b_dead): (PublishStats, Vec<ConnId>),
) -> (PublishStats, Vec<ConnId>) {
    a_dead.extend(b_dead);
    let stats = PublishStats {
        delivered: a.delivered + b.delivered,
        killed_slow: a.killed_slow + b.killed_slow,
    };
    (stats, a_dead)
}

/// Tell each of `conns` how someone shows now: queued, or held until its snapshot
/// ([`Held`]).
fn tell_presence<'a>(
    conns: impl Iterator<Item = (&'a ConnId, &'a Conn)>,
    entry: PresenceEntry,
) -> (PublishStats, Vec<ConnId>) {
    let Some(text) = encode(&ServerFrame::PresenceUpdated(entry.clone())) else {
        return Default::default();
    };
    let ready = conns.filter(|(_, conn)| {
        let mut held = conn.held.lock().unwrap_or_else(|p| p.into_inner());
        match held.as_mut() {
            Some(held) => {
                held.insert(entry.user_id, entry.clone());
                false
            }
            None => true,
        }
    });
    deliver(ready, &text)
}

/// Queue `text` on each of `conns`; a full queue kills its connection (slow consumer).
/// Returns the counts and the connections to unregister.
fn deliver<'a>(
    conns: impl Iterator<Item = (&'a ConnId, &'a Conn)>,
    text: &EncodedFrame,
) -> (PublishStats, Vec<ConnId>) {
    let mut stats = PublishStats::default();
    let mut dead = Vec::new();
    for (id, conn) in conns {
        match conn.tx.try_send(text.clone()) {
            Ok(()) => stats.delivered += 1,
            Err(mpsc::error::TrySendError::Full(_)) => {
                conn.kill.kill(KillReason::SlowConsumer);
                stats.killed_slow += 1;
                dead.push(*id);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => dead.push(*id),
        }
    }
    (stats, dead)
}
