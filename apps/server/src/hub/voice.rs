//! Who is in which voice channel (M2a slice 1). Ephemeral: it lives here, not in the
//! database, for as long as people are connected.
//!
//! One seat per account: joining elsewhere moves you. A seat belongs to the device
//! (session) that took it. When that device's last connection drops, the seat is held
//! for a grace period, so a network blip doesn't make you leave; the gateway arms the
//! timer and a reconnect in time cancels it. Changes go to the connections that can read
//! the channel and negotiated `voice.v1`, queued under the hub's lock so they arrive in
//! the order they were decided.
//!
//! A seat also says what its device is sharing (M2b) and whether its camera is on
//! (`camera.v1`), which end with the seat: when it ends, moves to another channel or
//! moves to another device (and when its device comes back from a dropped connection,
//! whose app says again). So does the round trip its device last reported
//! (`voice.ping.v1`, fast voice slice 2a): those go, gathered per room, to the devices
//! holding that room's seats only ([`Hub::send_pings`]).
//!
//! The terminal it shares (`terminal.v1`) ends sooner, with its device's connection; who
//! watches it is in [`super::terminals`]. Whom its person talks aside to (`voice.aside.v1`)
//! ends as a share does; who can be talked to is in [`super::asides`]. Who watches its screen
//! share, and the sound someone shares without a picture, are in [`super::company`].
//!
//! And a seat holds what its person may send there ([`MediaRights`]), as last read from
//! the database ([`Hub::hold_to`]): nobody shows as unmuted, sharing or on camera who may
//! not be, whichever of a change and a time-out came first.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, MAX_VOICE_PARTICIPANTS, SessionId, UserId};
use yapp_protocol::aside::AsideDto;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::ping::VoicePingDto;
use yapp_protocol::share::{ShareDto, ShareSlot, StartShareRequest};

use crate::authz::MediaRights;

use super::asides::AsideTurns;
use super::calls::CallEnded;
use super::company::{Company, CompanyRefused, OnlySound};
use super::terminals::{Shared, Terminals};
use super::{Conn, ConnId, Hub, Inner, PublishStats, deliver, encode};

/// One person's place in a voice channel.
#[derive(Debug, Clone, Copy)]
pub(super) struct Seat {
    pub(super) channel: ChannelId,
    pub(super) session: SessionId,
    /// Muted by choice. Shown as muted while deafened too, and back to this choice when
    /// they undeafen.
    self_mute: bool,
    pub(super) self_deaf: bool,
    /// What the owning device shares, as it told us: its first and its second
    /// ([`ShareSlot::index`]).
    sharing: Shares,
    /// The turn ([`Hub::request_turn`]) in which it last said so of each: one from before
    /// changes nothing.
    share_turns: [u64; 2],
    /// The owning device's camera is on, as it told us.
    camera: bool,
    /// The terminal the owning device shares.
    pub(super) terminal: Option<Shared>,
    /// Whom the person talks aside to, and whether they do now, as the owning device told us.
    pub(super) aside: Option<AsideDto>,
    pub(super) aside_turns: AsideTurns,
    /// The bot the person speaks to, as the owning device told us ([`Hub::ask`]).
    asking: Option<UserId>,
    /// The turn it last said so in: one from before changes nothing.
    ask_turn: u64,
    /// What the person may send here, and the turn it was read in ([`Hub::rights_turn`]);
    /// `None` until first read, just after sitting down.
    rights: Option<(u64, MediaRights)>,
    /// Taken back after a restart, and not held to what was read since: what the media
    /// server lets them send, and what their app believes, may be anything.
    taken_back: bool,
    /// The owning device's latest round trip to the media server, in milliseconds, as it
    /// told us (already clamped), and when it did.
    rtt_ms: Option<(u32, Instant)>,
    /// Set while the owning device has no connection: the grace timer that may end the
    /// seat carries this number, so a timer from an earlier drop does nothing.
    dropped: Option<u64>,
    /// What it was told of a direct connection. A new seat, or one in another room, starts
    /// without.
    direct: DirectWord,
}

/// What a seat's device was last told of a direct connection (`calls.direct.v1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum DirectWord {
    #[default]
    Nothing,
    /// It was offered one with this seat, which may be gone by now.
    With(UserId, SessionId),
    /// The one it was offered is over.
    Over,
}

/// The shares of one device, by [`ShareSlot::index`].
pub type Shares = [Option<ShareDto>; 2];

impl Seat {
    pub(super) fn state(&self, user: UserId) -> VoiceStateDto {
        VoiceStateDto {
            user_id: user,
            channel_id: self.channel,
            self_mute: self.self_mute || self.self_deaf,
            self_deaf: self.self_deaf,
            sharing: self.sharing[ShareSlot::First.index()],
            camera: self.camera,
            muted_by_staff: self.rights.is_some_and(|(_, r)| r.muted_until.is_some()),
            terminal: self.terminal.filter(|t| t.confirmed).map(|t| t.share),
            aside: self.aside,
            second_share: self.sharing[ShareSlot::Second.index()],
            asking: self.asking,
        }
    }

    /// Since when their screen share in `slot` is on, if it is.
    pub(super) fn shares_screen_since(&self, slot: ShareSlot) -> Option<OffsetDateTime> {
        self.sharing[slot.index()].map(|share| share.since)
    }

    /// They may send what `needs` asks for, as far as is known.
    pub(super) fn may(&self, needs: impl Fn(MediaRights) -> bool) -> bool {
        self.rights.is_none_or(|(_, rights)| needs(rights))
    }

    /// What is on that they may no longer send goes off; coming back is theirs to do. Nor
    /// does anyone who hears nothing talk aside.
    fn silence(&mut self) {
        self.self_mute |= !self.may(|r| r.speak);
        if !self.may(|r| r.share_screen) {
            self.sharing = Shares::default();
        }
        self.camera &= self.may(|r| r.camera);
        self.terminal = self.terminal.filter(|_| self.may(|r| r.share_terminal));
        self.aside = self.aside.filter(|_| self.may(|r| r.speak));
        self.asking = self.asking.filter(|_| self.may(|r| r.speak));
        if let Some(aside) = &mut self.aside {
            aside.talking &= !self.self_deaf;
        }
    }
}

/// How someone sits down: as muted and deafened as their app says, and with the share and the
/// sound that went on while the server restarted, if any ([`Hub::reclaim_seat`]). Others are told all of
/// it at once. If anything else was settled about their seat since the `turn` they asked in
/// ([`Hub::seat_turn`]), they don't: an app that got no answer in time asks again, or
/// leaves, and the first request may come through after that.
#[derive(Debug, Clone)]
pub struct Arrival {
    pub turn: u64,
    pub self_mute: bool,
    pub self_deaf: bool,
    pub sharing: Shares,
    pub only_sound: Option<OnlySound>,
}

impl Arrival {
    pub fn new(turn: u64, self_mute: bool, self_deaf: bool) -> Self {
        Arrival {
            turn,
            self_mute,
            self_deaf,
            sharing: Shares::default(),
            only_sound: None,
        }
    }
}

/// Something about a seat that the media server must follow ([`Hub::on_seat_change`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatChange {
    /// It ended.
    Ended,
    /// What its person may send isn't what it was `before` (`None`: it wasn't read yet).
    Rights { before: Option<MediaRights> },
    /// Its person stopped sharing a terminal.
    Terminal,
    /// It was taken back after a restart, and what its person may send is read: what the
    /// media server lets them send isn't known here.
    TakenBack,
    /// No seat: a bot's place to play there ended ([`super::places`]).
    PlaceEnded,
}

/// What became of a change of mute or deafen ([`Hub::update_voice`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceUpdated {
    Done,
    /// They aren't in voice.
    NotSeated,
    /// Unmuting, by someone who may not speak there now: they stay muted.
    MayNotSpeak,
}

/// What someone may send in their room ([`Hub::seat_rights`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeatRights {
    pub rights: MediaRights,
    /// Their app publishes its microphone again when told it may (`voice.host.v1`);
    /// others do so only as they connect.
    pub republishes: bool,
    /// They share a terminal, or are about to: they may send data.
    pub shares_terminal: bool,
}

/// Someone's seat going to another room ([`Hub::move_seat`]).
#[derive(Debug, Clone, Copy)]
pub struct SeatMove {
    pub user: UserId,
    pub from: ChannelId,
    pub to: ChannelId,
    /// Who moves them, to tell them; `None` for themselves.
    pub by: Option<UserId>,
    /// What they may send in the new room, read in `turn` ([`Hub::rights_turn`]).
    pub turn: u64,
    pub rights: MediaRights,
}

/// Why a seat wasn't moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveRefused {
    /// It isn't in that room.
    NotThere,
    /// Its device is gone just now.
    Reconnecting,
    /// Its app doesn't speak `voice.host.v1`, so it couldn't say what happened.
    AppTooOld,
    Full,
}

/// Why a join was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinRefused {
    /// The joining device has no gateway connection, so it couldn't hear about changes
    /// or be noticed leaving.
    NotConnected,
    /// The channel holds [`MAX_VOICE_PARTICIPANTS`] already.
    Full,
    /// The join would start a call, and its starter has started too many lately.
    Limited { retry_after_s: u64 },
    /// They left, or joined somewhere again, after asking for this ([`Arrival`]).
    Overtaken,
    /// No seat to take back after a restart ([`Hub::reclaim_seat`]).
    NothingToReclaim,
}

/// Why a camera wasn't turned on ([`Hub::start_camera`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraRefused {
    /// The device doesn't hold the seat there.
    NotSeated,
    /// The room has as many cameras on as it may.
    Full,
}

/// What became of a round trip reported ([`Hub::report_ping`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PingReported {
    /// The reporting device doesn't hold a seat.
    NotSeated,
    /// Kept; it goes out with the room's next `voice.pings`, already on its way.
    Kept,
    /// Kept, and the first for `channel` since its last `voice.pings`: call
    /// [`Hub::send_pings`] for it after a moment, gathering what else comes in meanwhile.
    First(ChannelId),
}

/// Where [`Hub::on_seat_change`] reports.
pub type SeatChanges = tokio::sync::mpsc::UnboundedSender<(UserId, ChannelId, SeatChange)>;

#[derive(Default)]
pub(super) struct Seats {
    pub(super) by_user: std::collections::HashMap<UserId, Seat>,
    pub(super) terminals: Terminals,
    pub(super) company: Company,
    next_drop: u64,
    /// Rooms with a round trip reported since their last `voice.pings`.
    pings_waiting: HashSet<ChannelId>,
    next_turn: AtomicU64,
    /// The turn ([`Hub::seat_turn`]) in which each person's seat was last settled since this
    /// server started: they left, were taken out, or asked for the seat they then got.
    settled: HashMap<UserId, u64>,
}

impl Seats {
    fn turn(&self) -> u64 {
        self.next_turn.fetch_add(1, Ordering::Relaxed)
    }

    /// `user`'s seat, or that they have none, is settled as of now.
    fn settle(&mut self, user: UserId) {
        let now = self.turn();
        self.settled.insert(user, now);
    }

    /// Whether `user`'s seat was settled after `turn`: what was asked for then is too late.
    fn settled_since(&self, user: UserId, turn: u64) -> bool {
        self.settled.get(&user).is_some_and(|last| *last > turn)
    }

    /// Refuses a join asked for in `turn` that came too late ([`Self::settled_since`]).
    pub(super) fn in_time(&self, user: UserId, turn: u64) -> Result<(), JoinRefused> {
        match self.settled_since(user, turn) {
            true => Err(JoinRefused::Overtaken),
            false => Ok(()),
        }
    }

    /// Whether anyone is in `channel`.
    pub(super) fn anyone_in(&self, channel: ChannelId) -> bool {
        self.by_user.values().any(|s| s.channel == channel)
    }

    /// Where `user` is.
    pub(super) fn channel_of(&self, user: UserId) -> Option<ChannelId> {
        self.by_user.get(&user).map(|s| s.channel)
    }

    /// Where `user` sits, and with which device.
    pub(super) fn holder(&self, user: UserId) -> Option<(ChannelId, SessionId)> {
        self.by_user.get(&user).map(|s| (s.channel, s.session))
    }

    /// `user` took their seat back after a restart: once what they may send is read, the
    /// media server and their app are told, whatever that is ([`Hub::hold_to`]).
    pub(super) fn taken_back(&mut self, user: UserId) {
        if let Some(seat) = self.by_user.get_mut(&user) {
            seat.taken_back = true;
        }
    }

    /// Who is in `channel`.
    pub(super) fn users_in(&self, channel: ChannelId) -> Vec<UserId> {
        let seated = self.by_user.iter().filter(|(_, s)| s.channel == channel);
        seated.map(|(u, _)| *u).collect()
    }

    /// Whether `user` may speak in `channel`, where their device `session` holds their
    /// seat; `None` if it doesn't.
    pub(super) fn may_speak(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
    ) -> Option<bool> {
        let seat = self.by_user.get(&user)?;
        (seat.session == session && seat.channel == channel).then(|| seat.may(|r| r.speak))
    }

    /// Whether `user` sits in `channel` and shares a screen there in `slot`.
    pub(super) fn shares_screen(&self, user: UserId, channel: ChannelId, slot: ShareSlot) -> bool {
        let seat = self.by_user.get(&user);
        seat.is_some_and(|s| s.channel == channel && s.shares_screen_since(slot).is_some())
    }

    /// How many in `channel` have their camera on.
    fn cameras_in(&self, channel: ChannelId) -> usize {
        let on = |s: &&Seat| s.channel == channel && s.camera;
        self.by_user.values().filter(on).count()
    }

    /// Who is in `channel`, each with the device that holds their seat.
    pub(super) fn devices_in(&self, channel: ChannelId) -> Vec<(UserId, SessionId)> {
        let seated = self.by_user.iter().filter(|(_, s)| s.channel == channel);
        seated.map(|(u, s)| (*u, s.session)).collect()
    }

    /// These two seats, in one call, were offered a direct connection with each other.
    pub(super) fn offer_direct(&mut self, a: (UserId, SessionId), b: (UserId, SessionId)) {
        for (one, other) in [(a, b), (b, a)] {
            if let Some(seat) = self.by_user.get_mut(&one.0) {
                seat.direct = DirectWord::With(other.0, other.1);
            }
        }
    }

    /// The offer `user`'s seat has standing: the call, their device and the other seat. None
    /// once either of the two seats was given up or taken from another device.
    pub(super) fn offered_direct(
        &self,
        user: UserId,
    ) -> Option<(ChannelId, SessionId, (UserId, SessionId))> {
        let seat = self.by_user.get(&user)?;
        let DirectWord::With(them, theirs) = seat.direct else {
            return None;
        };
        let their_seat = self.by_user.get(&them)?;
        let stands = their_seat.channel == seat.channel
            && their_seat.session == theirs
            && their_seat.direct == DirectWord::With(user, seat.session);
        stands.then_some((seat.channel, seat.session, (them, theirs)))
    }

    /// No offer stands for `user`'s seat any more, nor for the one it was with.
    pub(super) fn withdraw_direct(&mut self, user: UserId) {
        let Some((_, _, (them, _))) = self.offered_direct(user) else {
            return;
        };
        for one in [user, them] {
            if let Some(seat) = self.by_user.get_mut(&one) {
                seat.direct = DirectWord::Over;
            }
        }
    }

    /// The seat in `channel` that was offered a direct connection with a seat of `user`'s
    /// that was replaced since, with no new offer: it's over for that one too.
    pub(super) fn settle_direct(
        &mut self,
        user: UserId,
        channel: ChannelId,
    ) -> Option<(UserId, SessionId)> {
        let mut there = self.by_user.iter().filter(|(_, s)| s.channel == channel);
        let (them, _) = there.find(|(them, seat)| {
            matches!(seat.direct, DirectWord::With(with, _) if with == user)
                && self.offered_direct(**them).is_none()
        })?;
        let them = *them;
        let seat = self.by_user.get_mut(&them)?;
        seat.direct = DirectWord::Over;
        Some((them, seat.session))
    }

    /// `user`'s seat, if `session` holds it and was ever offered a direct connection: the
    /// call, and whether the offer stands.
    pub(super) fn direct_word(
        &self,
        user: UserId,
        session: SessionId,
    ) -> Option<(ChannelId, bool)> {
        let seat = self.by_user.get(&user).filter(|s| s.session == session)?;
        let told = seat.direct != DirectWord::Nothing;
        told.then(|| (seat.channel, self.offered_direct(user).is_some()))
    }

    fn states_in(&self, channel: ChannelId) -> Vec<VoiceStateDto> {
        let mut states: Vec<_> = self
            .by_user
            .iter()
            .filter(|(_, s)| s.channel == channel)
            .map(|(u, s)| s.state(*u))
            .collect();
        states.sort_by_key(|s| s.user_id);
        states
    }
}

/// Frames decided under one lock, queued in order.
#[derive(Default)]
pub(super) struct Outbox {
    stats: PublishStats,
    dead: Vec<ConnId>,
    /// Seats the media server must follow, (who, where, what).
    pub(super) changed: Vec<(UserId, ChannelId, SeatChange)>,
    /// Calls in conversations that ended.
    pub(super) calls_ended: Vec<CallEnded>,
    /// Who is in a room, or listens there, may have changed.
    pub(super) rooms_moved: bool,
}

impl Inner {
    /// `user`'s connections from `session` that speak what `speaks` asks for.
    pub(super) fn conns_of(
        &self,
        user: UserId,
        session: SessionId,
        speaks: fn(&Conn) -> bool,
    ) -> impl Iterator<Item = (&ConnId, &Conn)> {
        let conns = self.by_user.get(&user).into_iter().flatten();
        conns.filter(move |(id, c)| {
            speaks(c) && self.conns.get(id).is_some_and(|e| e.session == session)
        })
    }

    /// Hold who watches a terminal or a screen, who is talked to aside, and who listens to
    /// whom, to what is so now. To be called after each change of a seat, a connection or a
    /// block, under the same lock.
    pub(super) fn hold_company(&mut self, out: &mut Outbox) {
        self.hold_terminals(out);
        self.hold_asides(out);
        self.hold_audiences(out);
    }

    /// Whether `user`'s device `session` speaks `voice.host.v1` now.
    fn speaks_hosting(&self, user: UserId, session: SessionId) -> bool {
        self.conns_of(user, session, |c| c.voice_host)
            .next()
            .is_some()
    }
}

impl Outbox {
    /// Queue `text` on `conns`.
    pub(super) fn deliver<'a>(
        &mut self,
        conns: impl Iterator<Item = (&'a ConnId, &'a Conn)>,
        text: &super::EncodedFrame,
    ) {
        let (stats, dead) = deliver(conns, text);
        self.stats.delivered += stats.delivered;
        self.stats.killed_slow += stats.killed_slow;
        self.dead.extend(dead);
    }

    /// Queue `frame` for `channel`'s readers that speak `voice.v1`.
    pub(super) fn tell(&mut self, inner: &Inner, channel: ChannelId, frame: &ServerFrame) {
        let Some(text) = encode(frame) else { return };
        let Some(conns) = inner.by_channel.get(&channel) else {
            return;
        };
        self.deliver(conns.iter().filter(|(_, c)| c.voice), &text);
    }

    /// Queue for each of `user`'s `voice.v1` connections whether its device holds their
    /// seat, now at `seat` (device and channel) or nowhere.
    fn seat(&mut self, inner: &Inner, user: UserId, seat: Option<(SessionId, ChannelId)>) {
        let Some(conns) = inner.by_user.get(&user) else {
            return;
        };
        for here in [true, false] {
            let channel_id = if here { seat.map(|(_, c)| c) } else { None };
            let Some(text) = encode(&ServerFrame::VoiceSeat { channel_id }) else {
                return;
            };
            let on_device = |id: &ConnId| {
                let session = inner.conns.get(id).map(|e| e.session);
                seat.is_some_and(|(s, _)| Some(s) == session)
            };
            let chosen = conns
                .iter()
                .filter(|(id, c)| c.voice && on_device(id) == here);
            self.deliver(chosen, &text);
        }
    }

    /// Queue `frame` for `user`'s device `session`, on its connections that speak
    /// `voice.host.v1`.
    fn host(&mut self, inner: &Inner, user: UserId, session: SessionId, frame: &ServerFrame) {
        self.for_device(inner, (user, session), |c| c.voice_host, frame);
    }

    /// Queue `frame` for someone's device, on its connections that speak what `speaks`
    /// asks for.
    pub(super) fn for_device(
        &mut self,
        inner: &Inner,
        (user, session): (UserId, SessionId),
        speaks: fn(&Conn) -> bool,
        frame: &ServerFrame,
    ) {
        let Some(text) = encode(frame) else { return };
        self.deliver(inner.conns_of(user, session, speaks), &text);
    }

    /// Queue what `user` may send where they sit, for the device they sit with.
    fn rights(&mut self, inner: &Inner, user: UserId) {
        let Some(seat) = inner.seats.by_user.get(&user) else {
            return;
        };
        let Some((_, rights)) = seat.rights else {
            return;
        };
        self.host(inner, user, seat.session, &told(seat.channel, rights));
    }

    /// `user`'s seat in `channel` is gone (they're already out of the seats).
    fn left(&mut self, inner: &mut Inner, user: UserId, channel: ChannelId) {
        self.changed.push((user, channel, SeatChange::Ended));
        inner.seats.settle(user);
        inner.rooms.left(channel);
        let frame = ServerFrame::VoiceLeft {
            user_id: user,
            channel_id: channel,
        };
        self.tell(inner, channel, &frame);
        self.left_call(inner, user, channel);
    }
}

/// `rights` in `channel`, as the one who has them is told.
fn told(channel: ChannelId, rights: MediaRights) -> ServerFrame {
    let (reason, until) = rights.reason().unzip();
    ServerFrame::VoiceRights {
        channel_id: channel,
        sources: crate::media::sources(rights),
        reason,
        until: until.flatten(),
    }
}

impl Inner {
    /// A connection of `session` registered: if its seat was waiting out a drop, keep it.
    /// What it shared, its camera and whom it talked aside to went with the connection, as
    /// for a rejoin: an app that goes on with any of it says so again.
    /// `turn` is [`Hub::request_turn`]'s now: what was asked for before counts no more.
    pub(super) fn voice_reconnected(
        &mut self,
        user: UserId,
        session: SessionId,
        turn: u64,
        out: &mut Outbox,
    ) {
        let Some(seat) = self.seats.by_user.get_mut(&user) else {
            return;
        };
        if seat.session != session || seat.dropped.take().is_none() {
            return;
        }
        let before = seat.state(user);
        seat.camera = false;
        seat.sharing = Shares::default();
        seat.share_turns = [turn; 2];
        seat.aside = None;
        seat.aside_turns = AsideTurns::since(turn);
        seat.asking = None;
        seat.ask_turn = turn;
        let (now, channel) = (seat.state(user), seat.channel);
        if now != before {
            out.tell(self, channel, &ServerFrame::VoiceJoined(now));
        }
    }
}

impl Hub {
    /// Seat `user` in `channel` from `session`, leaving any other voice channel. The
    /// caller has checked that `channel` is a voice channel they can read. Returns
    /// everyone in the channel, them included.
    pub fn join_voice(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        arrival: Arrival,
    ) -> Result<Vec<VoiceStateDto>, JoinRefused> {
        let turn = arrival.turn;
        let allow = |inner: &Inner| inner.seats.in_time(user, turn);
        let seated = self.take_seat(user, session, channel, arrival, allow, |_, _| ());
        seated.map(|(states, ())| states)
    }

    /// [`Hub::join_voice`], under one lock: `allow` may refuse before the seat is
    /// taken, and `then` runs with the seat taken and its frames queued.
    pub(super) fn take_seat<R>(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        arrival: Arrival,
        allow: impl FnOnce(&Inner) -> Result<(), JoinRefused>,
        then: impl FnOnce(&mut Inner, &mut Outbox) -> R,
    ) -> Result<(Vec<VoiceStateDto>, R), JoinRefused> {
        let mut out = Outbox::default();
        let seated = {
            let mut inner = self.write();
            if !inner.session_connected(user, session) {
                return Err(JoinRefused::NotConnected);
            }
            let held = inner.seats.by_user.get(&user).copied();
            let previous = held.map(|s| s.channel);
            if previous != Some(channel)
                && inner.seats.states_in(channel).len() >= MAX_VOICE_PARTICIPANTS
            {
                return Err(JoinRefused::Full);
            }
            allow(&inner)?;
            // Joining, even again from the same device, starts not sharing and with the
            // camera off: an app still sharing, or still showing it, says so again.
            let since = self.request_turn();
            let seat = Seat {
                channel,
                session,
                self_mute: arrival.self_mute,
                self_deaf: arrival.self_deaf,
                sharing: arrival.sharing,
                share_turns: [since; 2],
                camera: false,
                terminal: None,
                aside: None,
                aside_turns: AsideTurns::since(since),
                asking: None,
                ask_turn: since,
                // Joining again where they are: what they may send is as it was.
                rights: held.filter(|s| s.channel == channel).and_then(|s| s.rights),
                taken_back: (held.filter(|s| s.channel == channel)).is_some_and(|s| s.taken_back),
                rtt_ms: None,
                dropped: None,
                direct: DirectWord::Nothing,
            };
            inner.seats.by_user.insert(user, seat);
            inner.watch_nothing(user, &mut out);
            (inner.seats.company).sits_down(user, channel, since, arrival.only_sound);
            inner.hold_company(&mut out);
            if let Some(old) = previous.filter(|old| *old != channel) {
                out.left(&mut inner, user, old);
            }
            out.tell(&inner, channel, &ServerFrame::VoiceJoined(seat.state(user)));
            out.seat(&inner, user, Some((session, channel)));
            inner.tell_company(user, session, &mut out);
            // The seat may have come from another device, which was told why.
            if seat.rights.is_some_and(|(_, r)| r.reason().is_some()) {
                out.rights(&inner, user);
            }
            let after = then(&mut inner, &mut out);
            // As of when they asked, whatever they left for it: a join asked for since may
            // still come.
            inner.seats.settled.insert(user, arrival.turn);
            (inner.seats.states_in(channel), after)
        };
        self.finish_voice(out);
        Ok(seated)
    }

    /// Change `user`'s mute or deafen; `None` keeps a flag. Someone who may not speak
    /// stays muted, whatever else changes.
    pub fn update_voice(
        &self,
        user: UserId,
        self_mute: Option<bool>,
        self_deaf: Option<bool>,
    ) -> VoiceUpdated {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let Some(seat) = inner.seats.by_user.get_mut(&user) else {
                return VoiceUpdated::NotSeated;
            };
            let before = seat.state(user);
            let wanted = self_mute.unwrap_or(seat.self_mute);
            seat.self_mute = wanted;
            seat.self_deaf = self_deaf.unwrap_or(seat.self_deaf);
            seat.silence();
            let (now, channel) = (seat.state(user), seat.channel);
            if now != before {
                out.tell(&inner, channel, &ServerFrame::VoiceJoined(now));
            } else if seat.self_mute != wanted && !seat.self_deaf {
                return VoiceUpdated::MayNotSpeak;
            }
        }
        self.finish_voice(out);
        VoiceUpdated::Done
    }

    /// A turn for reading what someone may send, taken before the read: of two reads,
    /// the one begun later counts ([`Self::hold_to`]).
    pub fn rights_turn(&self) -> u64 {
        self.next_rights_turn.fetch_add(1, Ordering::Relaxed)
    }

    /// Hold `user`'s seat in `channel` to `rights`, read in `turn`: what they may no
    /// longer send shows as off to others at once, and the media server is told. Nothing
    /// is turned on for them. A read begun before the one the seat has is stale and
    /// changes nothing. Returns what they may send now; `None` if they sit elsewhere.
    pub fn hold_to(
        &self,
        user: UserId,
        channel: ChannelId,
        turn: u64,
        rights: MediaRights,
    ) -> Option<MediaRights> {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let seat = inner.seats.by_user.get_mut(&user)?;
            if seat.channel != channel {
                return None;
            }
            let held = seat.rights;
            if let Some((_, newer)) = held.filter(|(at, _)| *at > turn) {
                return Some(newer);
            }
            let before = seat.state(user);
            seat.rights = Some((turn, rights));
            let taken_back = std::mem::take(&mut seat.taken_back);
            seat.silence();
            let now = seat.state(user);
            if now != before {
                out.tell(&inner, channel, &ServerFrame::VoiceJoined(now));
            }
            inner.hold_company(&mut out);
            let before = held.map(|(_, rights)| rights);
            // What's held back and why is said from the start; that nothing is, only when
            // something was, or may have been before a restart. A role may let them speak
            // and still not share.
            let said = |rights: MediaRights| (crate::media::sources(rights), rights.reason());
            if taken_back || said(before.unwrap_or(MediaRights::ALL)) != said(rights) {
                out.rights(&inner, user);
            }
            if taken_back {
                out.changed.push((user, channel, SeatChange::TakenBack));
            } else if before != Some(rights) {
                let change = SeatChange::Rights { before };
                out.changed.push((user, channel, change));
            }
        }
        self.finish_voice(out);
        Some(rights)
    }

    /// What `user` may send in `channel`, if they sit there and it was read, and whether
    /// their app publishes its microphone again when it may.
    pub fn seat_rights(&self, user: UserId, channel: ChannelId) -> Option<SeatRights> {
        let inner = self.read();
        let seat = inner.seats.by_user.get(&user)?;
        let (_, rights) = seat.rights.filter(|_| seat.channel == channel)?;
        Some(SeatRights {
            rights,
            republishes: inner.speaks_hosting(user, seat.session),
            shares_terminal: seat.terminal.is_some(),
        })
    }

    /// What holds `user`'s device `session` back in the call it's in, if anything does, for
    /// one that just connected.
    pub fn held_back(&self, user: UserId, session: SessionId) -> Option<ServerFrame> {
        let inner = self.read();
        let seat = (inner.seats.by_user.get(&user)).filter(|s| s.session == session)?;
        let (_, rights) = seat.rights.filter(|(_, r)| r.reason().is_some())?;
        Some(told(seat.channel, rights))
    }

    /// Move `user`'s seat to another room, on the same device: they stay as muted or
    /// deafened as they were, or more if they may not speak there, and stop sharing and
    /// showing a camera. Only a seat that's in `from` now moves; it never makes one. The
    /// caller checked that they may be in the new room, and looks again after.
    pub fn move_seat(&self, to_do: SeatMove) -> Result<(), MoveRefused> {
        let SeatMove { user, from, to, .. } = to_do;
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let held = inner.seats.by_user.get(&user).copied();
            let Some(held) = held.filter(|s| s.channel == from) else {
                return Err(MoveRefused::NotThere);
            };
            if held.dropped.is_some() || !inner.session_connected(user, held.session) {
                return Err(MoveRefused::Reconnecting);
            }
            if !inner.speaks_hosting(user, held.session) {
                return Err(MoveRefused::AppTooOld);
            }
            if inner.seats.states_in(to).len() >= MAX_VOICE_PARTICIPANTS {
                return Err(MoveRefused::Full);
            }
            let since = self.request_turn();
            let mut seat = Seat {
                channel: to,
                sharing: Shares::default(),
                share_turns: [since; 2],
                camera: false,
                terminal: None,
                aside: None,
                aside_turns: AsideTurns::since(since),
                asking: None,
                ask_turn: since,
                rights: Some((to_do.turn, to_do.rights)),
                taken_back: false,
                rtt_ms: None,
                direct: DirectWord::Nothing,
                ..held
            };
            seat.silence();
            inner.seats.by_user.insert(user, seat);
            inner.seats.company.sits_down(user, to, since, None);
            if let Some(by) = to_do.by {
                let moved = ServerFrame::VoiceMoved { by, from, to };
                out.host(&inner, user, seat.session, &moved);
            }
            inner.hold_company(&mut out);
            out.left(&mut inner, user, from);
            out.tell(&inner, to, &ServerFrame::VoiceJoined(seat.state(user)));
            out.seat(&inner, user, Some((seat.session, to)));
            inner.tell_company(user, seat.session, &mut out);
            if to_do.rights.reason().is_some() {
                out.rights(&inner, user);
            }
        }
        self.finish_voice(out);
        Ok(())
    }

    /// End `user`'s seat in `channel` because `by` disconnected them, and say so to
    /// their device. False if they aren't there.
    pub fn disconnect(&self, user: UserId, channel: ChannelId, by: UserId) -> bool {
        let why = ServerFrame::VoiceDisconnected {
            by,
            channel_id: channel,
        };
        let there = |seat: &Seat| seat.channel == channel;
        self.unseat_saying(user, there, Some(&why)).is_some()
    }

    /// Everyone's seats: who sits, and where.
    pub fn voice_seats(&self) -> Vec<(UserId, ChannelId)> {
        let inner = self.read();
        let seats = inner.seats.by_user.iter();
        seats.map(|(user, seat)| (*user, seat.channel)).collect()
    }

    /// Whose rights were to change by themselves by `now` ([`MediaRights::until`]).
    pub fn rights_over(&self, now: OffsetDateTime) -> Vec<UserId> {
        let over = |s: &Seat| {
            let until = s.rights.and_then(|(_, rights)| rights.until());
            until.is_some_and(|until| until <= now)
        };
        let inner = self.read();
        let seats = inner.seats.by_user.iter();
        seats.filter(|(_, s)| over(s)).map(|(u, _)| *u).collect()
    }

    /// `user`'s device `session` started its share in `slot` in `channel` at `now` (or switched to
    /// something else, keeping the time it started), as it asked in `turn`. Not there unless
    /// that device holds their seat there and they may share.
    pub fn start_sharing(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        (slot, req): (ShareSlot, StartShareRequest),
        now: OffsetDateTime,
    ) -> Result<(), CompanyRefused> {
        let mut refused = CompanyRefused::NotThere;
        let done = self.change_seat(user, session, |_, seat| {
            if seat.channel != channel || !seat.may(|r| r.share_screen) {
                return false;
            }
            let at = slot.index();
            if turn < seat.share_turns[at] {
                refused = CompanyRefused::Overtaken;
                return false;
            }
            seat.share_turns[at] = turn;
            let since = seat.sharing[at].map_or(now, |s| s.since);
            let share = ShareDto {
                kind: req.kind,
                since,
                sound: req.sound,
            };
            seat.sharing[at] = Some(share.in_slot(slot));
            true
        });
        done.then_some(()).ok_or(refused)
    }

    /// `user`'s device `session` stopped its share in `slot`, as it said in `turn`. Nothing
    /// happens unless it holds their seat, nor to a share asked for later.
    pub fn stop_sharing(&self, user: UserId, session: SessionId, turn: u64, slot: ShareSlot) {
        self.change_seat(user, session, |_, seat| {
            let at = slot.index();
            if turn < seat.share_turns[at] {
                return false;
            }
            seat.share_turns[at] = turn;
            seat.sharing[at] = None;
            true
        });
    }

    /// `user`'s device `session` turned its camera on in `channel`, unless `channel`
    /// has `max` cameras on already. One already on stays on.
    pub fn start_camera(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        max: usize,
    ) -> Result<(), CameraRefused> {
        let mut full = false;
        let on = self.change_seat(user, session, |seats, seat| {
            if seat.channel != channel || !seat.may(|r| r.camera) {
                return false;
            }
            // Counted under the same lock that turns it on: two at once can't both
            // take the last place.
            if !seat.camera && seats.cameras_in(channel) >= max {
                full = true;
                return false;
            }
            seat.camera = true;
            true
        });
        match (on, full) {
            (true, _) => Ok(()),
            (false, true) => Err(CameraRefused::Full),
            (false, false) => Err(CameraRefused::NotSeated),
        }
    }

    /// `user`'s device `session` turned its camera off. Nothing happens unless it holds
    /// their seat and its camera is on.
    pub fn stop_camera(&self, user: UserId, session: SessionId) {
        self.change_seat(user, session, |_, seat| {
            seat.camera = false;
            true
        });
    }

    /// Apply `change` to `user`'s seat if `session` holds it, and tell the channel if
    /// that changed what others see. `change` also sees everyone's seats as they were.
    /// False if it isn't there or `change` says no.
    pub(super) fn change_seat(
        &self,
        user: UserId,
        session: SessionId,
        change: impl FnOnce(&Seats, &mut Seat) -> bool,
    ) -> bool {
        let mut out = Outbox::default();
        let changed = {
            let mut inner = self.write();
            let Some(mut seat) = inner.seats.by_user.get(&user).copied() else {
                return false;
            };
            if seat.session != session {
                return false;
            }
            let before = seat.state(user);
            if !change(&inner.seats, &mut seat) {
                return false;
            }
            inner.seats.by_user.insert(user, seat);
            let (now, channel) = (seat.state(user), seat.channel);
            if now != before {
                out.tell(&inner, channel, &ServerFrame::VoiceJoined(now));
                // A share that ended has nobody who watches it.
                inner.hold_audiences(&mut out);
            }
            true
        };
        self.finish_voice(out);
        changed
    }

    /// `user`'s device `session`, in `channel`, speaks to the bot `to` from now on, or to none any
    /// more, as it said in `turn` (`voice.ask.v1`). False if it holds no seat there, may not
    /// speak, or something said later stands.
    pub fn ask(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        to: Option<UserId>,
    ) -> bool {
        self.change_seat(user, session, |_, seat| {
            let may = to.is_none() || seat.may(|r| r.speak);
            if seat.channel != channel || turn < seat.ask_turn || !may {
                return false;
            }
            seat.asking = to;
            seat.ask_turn = turn;
            true
        })
    }

    /// Keep `rtt_ms` (clamped by the caller) as the round trip of `user`'s seat, reported
    /// `now`, if `session` holds it. A seat taken again (rejoining, moving, another
    /// device) starts without one.
    pub fn report_ping(
        &self,
        user: UserId,
        session: SessionId,
        rtt_ms: u32,
        now: Instant,
    ) -> PingReported {
        let mut inner = self.write();
        let Some(seat) = inner.seats.by_user.get_mut(&user) else {
            return PingReported::NotSeated;
        };
        if seat.session != session {
            return PingReported::NotSeated;
        }
        seat.rtt_ms = Some((rtt_ms, now));
        let channel = seat.channel;
        if inner.seats.pings_waiting.insert(channel) {
            PingReported::First(channel)
        } else {
            PingReported::Kept
        }
    }

    /// Send `channel`'s latest round trips (`voice.pings`) to the devices holding its
    /// seats, on their connections that speak `voice.ping.v1`: never to anyone else who
    /// can read the channel, nor to their other devices. Everyone seated there gets the
    /// same list, sorted by user. A figure reported more than `max_age` before `now` is
    /// left out: its device went quiet (a dead network), and the number no longer says
    /// anything. Nothing goes when no figure is left.
    pub fn send_pings(&self, channel: ChannelId, now: Instant, max_age: Duration) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            inner.seats.pings_waiting.remove(&channel);
            let mut seated: Vec<(UserId, Seat)> = inner
                .seats
                .by_user
                .iter()
                .filter(|(_, s)| s.channel == channel)
                .map(|(u, s)| (*u, *s))
                .collect();
            seated.sort_by_key(|(u, _)| *u);
            let pings: Vec<VoicePingDto> = seated
                .iter()
                .filter_map(|(user, seat)| {
                    let (rtt_ms, at) = seat.rtt_ms?;
                    (now.saturating_duration_since(at) <= max_age).then_some(VoicePingDto {
                        user_id: *user,
                        rtt_ms,
                    })
                })
                .collect();
            if pings.is_empty() {
                return;
            }
            let frame = ServerFrame::VoicePings {
                channel_id: channel,
                pings,
            };
            let Some(text) = encode(&frame) else { return };
            for (user, seat) in &seated {
                let Some(conns) = inner.by_user.get(user) else {
                    continue;
                };
                let on_seat_device = |id: &ConnId| {
                    inner
                        .conns
                        .get(id)
                        .is_some_and(|e| e.session == seat.session)
                };
                out.deliver(
                    conns
                        .iter()
                        .filter(|(id, c)| c.voice_pings && on_seat_device(id)),
                    &text,
                );
            }
        }
        self.finish_voice(out);
    }

    /// Tell `changed` from now on of every seat that ends, or whose person may send
    /// something else than before: (who, where, what).
    pub fn on_seat_change(&self, changed: SeatChanges) {
        *self.seat_changes.lock().unwrap_or_else(|p| p.into_inner()) = Some(changed);
    }

    /// The voice channel whose seat `session` holds for `user`.
    pub fn voice_seat_here(&self, user: UserId, session: SessionId) -> Option<ChannelId> {
        self.voice_seat_of(user)
            .and_then(|(channel, seat)| (seat == session).then_some(channel))
    }

    /// The channel and device of `user`'s seat.
    pub fn voice_seat_of(&self, user: UserId) -> Option<(ChannelId, SessionId)> {
        self.read().seats.holder(user)
    }

    /// After a change decided under the lock: send its frames, and report changed seats
    /// and ended calls.
    pub(super) fn finish_voice(&self, out: Outbox) {
        if !out.changed.is_empty()
            && let Some(tx) = &*self.seat_changes.lock().unwrap_or_else(|p| p.into_inner())
        {
            for seat in out.changed {
                let _ = tx.send(seat);
            }
        }
        if !out.calls_ended.is_empty()
            && let Some(tx) = &*self.call_ends.lock().unwrap_or_else(|p| p.into_inner())
        {
            for call in out.calls_ended {
                let _ = tx.send(call);
            }
        }
        if out.rooms_moved {
            self.for_bots.moved.send_replace(());
        }
        self.finish(out.stats, out.dead);
    }

    /// Take `user` out of voice. Returns the channel they were in. Without a seat, one asked
    /// back before this isn't given any more.
    pub fn leave_voice(&self, user: UserId) -> Option<ChannelId> {
        self.write().seats.settle(user);
        self.unseat(user, |_| true)
    }

    /// Take `user` out of `channel`, if that's still where they are (they lost access).
    pub fn leave_voice_in(&self, user: UserId, channel: ChannelId) {
        self.unseat(user, |seat| seat.channel == channel);
    }

    /// A turn for asking for a seat, or for one back, taken as the request comes in: what is
    /// settled about their seat after it stands ([`Arrival`]).
    pub fn seat_turn(&self) -> u64 {
        self.read().seats.turn()
    }

    /// The voice channel `user` is in.
    pub fn voice_channel_of(&self, user: UserId) -> Option<ChannelId> {
        self.read().seats.by_user.get(&user).map(|s| s.channel)
    }

    /// Whether `user` sits in `channel` with their camera on, as their app said.
    pub fn camera_on(&self, user: UserId, channel: ChannelId) -> bool {
        self.read()
            .seats
            .by_user
            .get(&user)
            .is_some_and(|s| s.channel == channel && s.camera)
    }

    /// Whether `user` shares a screen in `channel`, for each [`ShareSlot`], as their device
    /// told us.
    pub fn shares_on(&self, user: UserId, channel: ChannelId) -> [bool; 2] {
        let inner = self.read();
        let seat = inner.seats.by_user.get(&user);
        let seat = seat.filter(|s| s.channel == channel);
        seat.map_or([false; 2], |s| s.sharing.map(|share| share.is_some()))
    }

    /// Everyone in voice in any of `channels` (for a connection's snapshot).
    pub fn voice_states(&self, channels: &[ChannelId]) -> Vec<VoiceStateDto> {
        let inner = self.read();
        let mut states: Vec<_> = inner
            .seats
            .by_user
            .iter()
            .filter(|(_, s)| channels.contains(&s.channel))
            .map(|(u, s)| s.state(*u))
            .collect();
        states.sort_by_key(|s| (s.channel_id, s.user_id));
        states
    }

    /// A connection of `session` ended. If that was the last one of the device that holds
    /// `user`'s seat, the seat starts its grace period: returns the number to pass to
    /// [`Hub::expire_voice`] when it ends.
    pub fn voice_device_gone(&self, user: UserId, session: SessionId) -> Option<u64> {
        let mut inner = self.write();
        if inner.session_connected(user, session) {
            return None;
        }
        let drop_id = inner.seats.next_drop;
        let seat = inner.seats.by_user.get_mut(&user)?;
        if seat.session != session || seat.dropped.is_some() {
            return None;
        }
        seat.dropped = Some(drop_id);
        inner.seats.next_drop += 1;
        Some(drop_id)
    }

    /// The grace period of drop `drop_id` ended: unseat `user` unless their device came
    /// back (or they moved) meanwhile.
    pub fn expire_voice(&self, user: UserId, drop_id: u64) {
        self.unseat(user, |seat| seat.dropped == Some(drop_id));
    }

    /// `session` was revoked (signed out): its seat ends now, without a grace period.
    pub(super) fn unseat_session(&self, session: SessionId) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let gone: Vec<(UserId, ChannelId)> = inner
                .seats
                .by_user
                .iter()
                .filter(|(_, s)| s.session == session)
                .map(|(u, s)| (*u, s.channel))
                .collect();
            for (user, channel) in gone {
                inner.seats.by_user.remove(&user);
                inner.hold_company(&mut out);
                out.left(&mut inner, user, channel);
                out.seat(&inner, user, None);
            }
        }
        self.finish_voice(out);
    }

    fn unseat(&self, user: UserId, when: impl FnOnce(&Seat) -> bool) -> Option<ChannelId> {
        self.unseat_saying(user, when, None)
    }

    /// End `user`'s seat if `when` takes it, telling its device `why` first.
    fn unseat_saying(
        &self,
        user: UserId,
        when: impl FnOnce(&Seat) -> bool,
        why: Option<&ServerFrame>,
    ) -> Option<ChannelId> {
        let mut out = Outbox::default();
        let channel = {
            let mut inner = self.write();
            let seat = inner.seats.by_user.get(&user).copied()?;
            if !when(&seat) {
                return None;
            }
            if let Some(why) = why {
                out.host(&inner, user, seat.session, why);
            }
            inner.seats.by_user.remove(&user);
            inner.hold_company(&mut out);
            out.left(&mut inner, user, seat.channel);
            out.seat(&inner, user, None);
            seat.channel
        };
        self.finish_voice(out);
        Some(channel)
    }
}
