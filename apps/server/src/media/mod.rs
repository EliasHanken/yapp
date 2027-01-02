//! The media service (M2a slice 2), as a port: YAPP's rules for voice media live here,
//! and a [`MediaBackend`] adapter carries them out on a particular media server.
//!
//! The app server decides who may be in which room (a voice seat, see [`crate::voice`])
//! and what they may send there ([`MediaRights`]); the media server carries the audio
//! and the shares. Taking a seat hands out a short-lived pass into that channel's room
//! only, listing the sources it may publish. When a seat ends, for whatever reason, the
//! person is taken out of the room, so a pass outliving the seat doesn't keep them in;
//! and every room is checked against the seats now and then, which also retries what
//! failed. When what someone may send changes while they're in (a time-out, T66), the
//! media server is told too: a pass says what holds only as they connect.
//! That check also holds cameras to what the seats say: the pass lets anyone
//! with the right publish one, but only a seat that said its camera is on
//! (`PUT /v1/voice/camera`, which counts the room's cap) may keep one. Data is for a
//! shared terminal (`terminal.v1`, T91): no pass allows it, and the media server is told
//! to take it from someone only for as long as their seat says they share one.
//!
//! Adapters: [`livekit`] (ADR-0009). Our own SFU on str0m would be another
//! (docs/research/own-sfu.md); nothing outside an adapter names a media server.

pub(crate) mod heard;
pub mod livekit;
mod older_passes;
mod speakers;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) use older_passes::{LOOK_EVERY, OlderPasses};
pub(crate) use speakers::hold as hold_speaker;
pub use speakers::{SPEAKS, SpeakerPass};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::{MediaEngine, MediaGrantDto};
use yapp_protocol::share::MediaSource;

use crate::app::AppState;
pub use crate::authz::MediaRights;
use crate::hub::{Hub, SeatChange, SeatRights};
use crate::voice::restart;

/// How long a pass lets you connect. The media server checks it only when connecting, so
/// it is kept just long enough to connect; reconnecting takes a fresh one. Taking someone
/// out also voids the passes and media-server tokens they hold
/// ([`livekit::LiveKit::revokes_tokens`]), so a pass doesn't outlive the seat.
pub const GRANT_TTL: Duration = Duration::from_secs(60);
/// How often the media server's rooms are checked against the seats.
pub const RECONCILE_EVERY: Duration = Duration::from_secs(15);
/// The most megabits a second each shared screen may use, unless whoever runs the server says
/// otherwise: enough for every size there is.
pub const MOST_SHARE_MBIT: u32 = 20;

pub use crate::ports::BoxFuture;

/// What a media server must do for YAPP. Adapters translate; the rules are in this module.
pub trait MediaBackend: Send + Sync + fmt::Debug {
    /// Which kind of media server this is; apps pick their call engine by it.
    fn engine(&self) -> MediaEngine;

    /// A credential that lets `pass.user` connect to `pass.channel`'s room
    /// ([`Occupant::of`] names it) between `not_before` and `expires_at`: to listen, and
    /// to publish `pass.sources` and nothing else, in that room only.
    fn admit(&self, pass: &Pass) -> Credential;

    /// A credential that lets a bot connect to a room, to send [`SPEAKS`] there and nothing
    /// else, and to receive no sound, no picture and no data that's for somebody else. LiveKit
    /// does give it data that's sent to everyone, so an app never sends that in a call.
    fn admit_speaker(&self, pass: &SpeakerPass) -> Credential;

    /// From when on a new pass for `who` lets them in, for its `not_before`. Waits a moment
    /// while they are being taken out ([`MediaBackend::evict`]), so that whoever leaves and
    /// joins again isn't taken out in their own place.
    fn passes_from<'a>(&'a self, _who: &'a Occupant) -> BoxFuture<'a, OffsetDateTime> {
        Box::pin(std::future::ready(OffsetDateTime::now_utc()))
    }

    /// Everyone connected to any room, as the media server sees it, what each may
    /// publish and what each does.
    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>>;

    /// Everyone connected to `room`, likewise.
    fn in_room<'a>(&'a self, room: &'a str) -> BoxFuture<'a, anyhow::Result<Vec<Present>>> {
        Box::pin(async move {
            let mut present = self.occupants().await?;
            present.retain(|p| p.who.room == room);
            Ok(present)
        })
    }

    /// From now on `who`, connected to their room, may send what `may` says there and
    /// nothing else; what they publish of the rest is taken down. They stay connected,
    /// and hear on. A pass from before still says what it said: whoever comes back with
    /// it isn't held to this. Returns the connection that is; `None` if they aren't there.
    /// For people only: whoever it is hears the room from then on.
    fn restrict<'a>(
        &'a self,
        who: &'a Occupant,
        may: &'a MaySend,
    ) -> BoxFuture<'a, anyhow::Result<Option<Connection>>>;

    /// Disconnect `who` from their room, and void the passes they hold there. Someone not
    /// there is already out: not an error, and their passes are voided all the same.
    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>>;

    /// Who just came into a room, by a message (`body`) the media server sent us of its own
    /// accord, with `signed` as its `Authorization`. `None` if it says something else. Whoever
    /// isn't the media server can send one too, so it's believed only if that shows it is its
    /// word, about this very body and from just now. One that never sends any has none to
    /// believe.
    fn who_came(&self, _signed: &str, _body: &[u8]) -> Result<Option<Occupant>, NotItsWord> {
        Err(NotItsWord)
    }
}

/// A message isn't the media server's, or not from just now ([`MediaBackend::who_came`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a message of the media server's from just now")]
pub struct NotItsWord;

/// What someone connected to a room may send there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaySend {
    /// The tracks they may publish ([`sources`]).
    pub sources: Vec<MediaSource>,
    /// Data, to whom they address it: only while they share a terminal, which is all
    /// it's for (`terminal.v1`). No pass ever says it.
    pub data: bool,
}

impl MaySend {
    /// What someone's `seat` says.
    fn of(seat: SeatRights) -> MaySend {
        MaySend {
            sources: sources(seat.rights),
            data: seat.shares_terminal,
        }
    }

    /// Everything a seat could ever say: for someone of whom it isn't known.
    pub(crate) fn anything() -> MaySend {
        MaySend {
            sources: every_source(),
            data: true,
        }
    }
}

/// Permission for one person to connect to one voice channel's room, for a short time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    pub user: UserId,
    pub channel: ChannelId,
    pub not_before: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    /// What they may publish there ([`sources`]).
    pub sources: Vec<MediaSource>,
}

/// What an adapter hands the app for a [`Pass`]: where to connect, and the secret that
/// gets you in.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    pub url: String,
    /// Never logged or shown.
    pub token: String,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Someone connected to a room on the media server, by the media server's names. Ours
/// are a channel id for the room and a user id for the person; anything else there
/// isn't ours and gets taken out.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Occupant {
    pub room: String,
    pub identity: String,
}

impl Occupant {
    /// `user` in `channel`'s room.
    pub fn of(user: UserId, channel: ChannelId) -> Self {
        Occupant {
            room: channel.to_string(),
            identity: user.to_string(),
        }
    }

    /// The seat this occupant would need, if the names are ours.
    pub(crate) fn seat(&self) -> Option<(UserId, ChannelId)> {
        let user = self.identity.parse().ok().map(UserId::from_uuid)?;
        let channel = self.room.parse().ok().map(ChannelId::from_uuid)?;
        Some((user, channel))
    }
}

/// One connection to a room, by the media server's name for it: someone who comes back
/// has another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection(pub String);

/// Someone in a room now ([`MediaBackend::occupants`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Present {
    pub who: Occupant,
    pub connection: Connection,
    /// What the media server lets them send, if it says.
    pub may_send: Option<MaySend>,
    /// The same of someone it lets receive nothing: a bot by its pass
    /// ([`MediaBackend::admit_speaker`]), and nobody else. `may_send` is `None` then.
    pub only_sends: Option<MaySend>,
    /// What they publish; [`MediaSource::Unknown`], which nobody may, for a track that
    /// isn't what its source says.
    pub sends: Vec<MediaSource>,
}

/// Whether someone with these rights may publish a source.
type Needs = fn(MediaRights) -> bool;

/// Which right each source needs, in the order a pass lists them.
const SOURCES: [(MediaSource, Needs); 5] = [
    (MediaSource::Microphone, |r| r.speak),
    (MediaSource::ScreenShare, |r| r.share_screen),
    (MediaSource::ScreenShareAudio, |r| r.share_screen && r.speak),
    (MediaSource::Camera, |r| r.camera),
    (MediaSource::SecondScreen, |r| r.share_screen),
];

/// Every source there is: what someone may publish where nobody says otherwise.
pub(crate) fn every_source() -> Vec<MediaSource> {
    SOURCES.map(|(source, _)| source).to_vec()
}

/// The sources someone with `rights` may publish.
pub fn sources(rights: MediaRights) -> Vec<MediaSource> {
    SOURCES
        .iter()
        .filter(|(_, needs)| needs(rights))
        .map(|(source, _)| *source)
        .collect()
}

/// A pass into `channel`'s room for `user`, who has `rights` there, good `from` when
/// [`MediaBackend::passes_from`] said. That is asked first: it may wait, and what someone may
/// do can change meanwhile. It tells their app that each screen they share may use
/// `most_share_mbit`.
pub fn grant(
    media: &dyn MediaBackend,
    user: UserId,
    channel: ChannelId,
    rights: MediaRights,
    from: OffsetDateTime,
    most_share_mbit: u32,
) -> MediaGrantDto {
    let pass = Pass {
        user,
        channel,
        not_before: from,
        expires_at: from + GRANT_TTL,
        sources: sources(rights),
    };
    let Credential { url, token } = media.admit(&pass);
    MediaGrantDto {
        engine: media.engine(),
        url,
        room: Occupant::of(user, channel).room,
        token,
        expires_at: pass.expires_at,
        sources: pass.sources,
        share_max_kbps: Some(most_share_mbit.saturating_mul(1000)),
    }
}

/// How the media server is made to let someone in a room publish what they may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Remedy {
    /// Tell it ([`MediaBackend::restrict`]): they stay connected, and hear on.
    Restrict,
    /// Take them out, for their app to come back with a fresh pass. When they may speak
    /// again on an app that publishes its microphone only as it connects (its track was
    /// taken down).
    Reconnect,
}

/// What it takes for someone the media server lets publish `can` to be let publish
/// `may`; `None` if that's the same. Their app `republishes` its microphone when it may
/// again, or not ([`crate::hub::SeatRights`]).
fn remedy(can: &[MediaSource], may: &[MediaSource], republishes: bool) -> Option<Remedy> {
    let speaks = |sources: &[MediaSource]| sources.contains(&MediaSource::Microphone);
    if within(can, may) && within(may, can) {
        None
    } else if speaks(may) && !speaks(can) && !republishes {
        Some(Remedy::Reconnect)
    } else {
        Some(Remedy::Restrict)
    }
}

/// Whether all of `sources` are in `allowed`.
pub(crate) fn within(sources: &[MediaSource], allowed: &[MediaSource]) -> bool {
    sources.iter().all(|s| allowed.contains(s))
}

/// Bring what the media server lets `user` send in `channel`'s room from `can` to what
/// their `seat` says. Returns their connection if it was told and they're there.
async fn follow_rights(
    media: &dyn MediaBackend,
    hub: &Hub,
    (user, channel): (UserId, ChannelId),
    can: &MaySend,
    seat: SeatRights,
) -> anyhow::Result<Option<Connection>> {
    let may = MaySend::of(seat);
    match remedy(&can.sources, &may.sources, seat.republishes) {
        None if can.data == may.data => Ok(None),
        // Someone not there yet gets a pass, or a check of the rooms, that says the same.
        None | Some(Remedy::Restrict) => tell(media, hub, user, channel).await,
        Some(Remedy::Reconnect) => {
            let who = Occupant::of(user, channel);
            media.evict(&who).await.map(|()| None)
        }
    }
}

/// Tell the media server what `user` may send in `channel`'s room, as their seat has it.
/// Several may tell it about one person at once, and what was read first can arrive last:
/// so whoever told it looks again, until what it was told is what holds. Returns their
/// connection, or `None` if they aren't there or their seat isn't.
pub(crate) async fn tell(
    media: &dyn MediaBackend,
    hub: &Hub,
    user: UserId,
    channel: ChannelId,
) -> anyhow::Result<Option<Connection>> {
    let who = Occupant::of(user, channel);
    let mut told = None;
    loop {
        // Without a seat its end follows, which takes them out.
        let Some(seat) = hub.seat_rights(user, channel) else {
            return Ok(None);
        };
        let may = MaySend::of(seat);
        match told {
            Some((before, connection)) if before == may => return Ok(connection),
            _ => {
                let connection = media.restrict(&who, &may).await?;
                told = Some((may, connection));
            }
        }
    }
}

/// A way in which a check ([`reconcile`]) can find someone past their seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Past {
    /// They publish a camera their seat says is off, or more than one.
    Camera,
    /// They publish more shared screens than their seat says are on.
    Shares,
    /// They publish more microphones than their seat accounts for.
    Microphones,
    /// They may still send data while they share no terminal.
    Data,
    /// They publish, or may publish, what their seat says they may not.
    Rights,
}

impl Past {
    /// Whether an honest app may be found so for a moment, as we or the media server
    /// weren't told yet.
    fn may_be_a_gap(self) -> bool {
        self != Past::Rights
    }
}

/// Who a check found past their seat, in which way, and when they first were. Each way
/// counts by itself: two gaps that have nothing to do with each other aren't a habit.
/// Remembered for as long as a pass can live, so nobody gets round it by not being there at
/// every check.
#[derive(Debug, Default)]
pub struct Suspects(HashMap<(Occupant, Past), Instant>);

impl Suspects {
    /// Of those `found` at `now` (each with the ways they're past their seat, none if
    /// they're in order), the ones past it in the same way for the second time, who start
    /// afresh; the others past it are remembered. What may be a gap is forgotten once its
    /// person is seen without it. Rights to publish aren't: whoever is held to them may
    /// still have a pass that says more, and come back with it between checks.
    fn seen_twice(&mut self, found: HashMap<Occupant, Vec<Past>>, now: Instant) -> Vec<Occupant> {
        self.0.retain(|(who, past), first| {
            let closed = |ways: &Vec<Past>| past.may_be_a_gap() && !ways.contains(past);
            now.duration_since(*first) < older_passes::LIVE_FOR
                && !found.get(who).is_some_and(closed)
        });
        let mut twice = Vec::new();
        for (who, ways) in found {
            let mut ways = ways.into_iter().map(|past| (who.clone(), past));
            if ways.clone().any(|way| self.0.contains_key(&way)) {
                self.0.retain(|(suspect, _), _| *suspect != who);
                twice.push(who);
            } else {
                self.0.extend(ways.by_ref().map(|way| (way, now)));
            }
        }
        twice
    }
}

/// Make the media server's rooms follow the seats: anyone in a room without a seat
/// there is taken out (a pass used after its seat ended, a removal that failed or was
/// lost, a room that's no voice channel). Someone who just rejoined has their seat
/// already, so they stay. Whoever may publish something else than their seat says is put
/// right (the media server didn't answer when it was told, or this server restarted).
///
/// Going past the seat at two checks (`suspects` remembers the first) gets someone taken
/// out, which voids the passes they hold:
/// - They may publish what their seat says they may not, or publish something that isn't
///   what it says it is, which nobody may. Once may be a time-out
///   on its way to the media server. Passes from before one are ended sooner than this
///   notices ([`OlderPasses`]), unless this server was restarted meanwhile and they weren't
///   in the room as they sat down again.
/// - They may send data and share no terminal, at two checks in a row. It is taken back
///   each time. One in order between forgets the first: they stopped sharing, and the
///   media server hadn't heard. It doesn't count at all for someone who shared as the
///   check began: they may have stopped since.
/// - They publish a camera while their seat says it's off, so a changed app can't get
///   past the room's cap by never saying it's on. An honest app says it's on before
///   publishing, but the seat forgets its camera when the app's connection to us drops
///   and comes back, and the app says it again within moments; the next check that finds
///   it in order forgets this one. The same goes for more than one camera. Taking someone
///   out, not muting the track: a mute is the publisher's to undo, while coming back in
///   takes a fresh pass from us.
/// - They publish a share, the first or the second, that their seat says is off, or two in
///   the place of one: a changed app could fill the call with pictures nobody is told of. As
///   with a camera, an honest app may be behind for a moment.
/// - They publish a second microphone track and their seat says that they talk aside to
///   nobody, or a third (`voice.aside.v1`): others could be talked to behind the call's
///   back. As with a camera, an honest app may be behind for a moment.
///
/// Bots that play there have no seat, and are held to their place at the first check
/// ([`hold_speaker`]).
pub async fn reconcile(
    media: &dyn MediaBackend,
    hub: &Hub,
    suspects: &mut Suspects,
) -> anyhow::Result<()> {
    let mut found = HashMap::new();
    let mut speakers = HashSet::new();
    let asked = Instant::now();
    // Before asking: whoever stops while it's answered did nothing wrong.
    let shared = hub.terminals_shared();
    for person in media.occupants().await? {
        if let ControlFlow::Break(plays) = hold_speaker(media, hub, &person).await {
            speakers.extend(plays);
            continue;
        }
        let who = person.who;
        let seat = who
            .seat()
            .filter(|(user, channel)| hub.voice_channel_of(*user) == Some(*channel));
        let Some((user, channel)) = seat else {
            take_out(media, &who).await;
            continue;
        };
        let sent = |source| person.sends.iter().filter(|s| **s == source).count();
        let accounted_for = 1 + usize::from(hub.talks_aside(user, channel));
        let mut ways = Vec::new();
        if sent(MediaSource::Camera) > usize::from(hub.camera_on(user, channel)) {
            ways.push(Past::Camera);
        }
        let screens = [MediaSource::ScreenShare, MediaSource::SecondScreen].map(sent);
        let mut screens = screens.into_iter().zip(hub.shares_on(user, channel));
        if screens.any(|(sent, on)| sent > usize::from(on)) {
            ways.push(Past::Shares);
        }
        if sent(MediaSource::Microphone) > accounted_for {
            ways.push(Past::Microphones);
        }
        // Not read yet: they're sitting down just now.
        if let Some(seat) = hub.seat_rights(user, channel) {
            let may = MaySend::of(seat);
            let can = person.may_send.unwrap_or_else(|| may.clone());
            // It's taken back all the same.
            let data_unsaid = can.data && !may.data && !shared.contains(&(user, channel));
            let publishes = |sources| within(sources, &may.sources);
            if !publishes(&can.sources) || !publishes(&person.sends) {
                ways.push(Past::Rights);
            }
            if data_unsaid {
                ways.push(Past::Data);
            }
            // Like taking out: tried again by the next check, and nobody waits for it.
            let followed = follow_rights(media, hub, (user, channel), &can, seat).await;
            if let Err(e) = followed {
                tracing::warn!(error = %e, room = %who.room, identity = %who.identity, "holding someone in a room to their rights failed");
            }
        }
        found.insert(who, ways);
    }
    hub.speakers_there(&speakers, asked);
    for who in suspects.seen_twice(found, Instant::now()) {
        tracing::warn!(room = %who.room, identity = %who.identity, "someone went on publishing what their seat doesn't say");
        take_out(media, &who).await;
    }
    Ok(())
}

/// Take `who` out in a check. One who can't be is tried again by the next check, and
/// doesn't keep the others in.
pub(crate) async fn take_out(media: &dyn MediaBackend, who: &Occupant) {
    if let Err(e) = media.evict(who).await {
        tracing::warn!(error = %e, room = %who.room, identity = %who.identity, "taking someone out of a room failed");
    }
}

/// Carry a change of `user`'s seat in `channel` out on the media server; `older` is told
/// when passes from before it say too much. `data_left` are those who stopped sharing a
/// terminal without a seat that says what they may send now: if they're back before their
/// old one's end is carried out, the media server may still take data from them.
async fn follow_seat(
    media: &dyn MediaBackend,
    hub: &Hub,
    older: &OlderPasses,
    data_left: &mut HashSet<Occupant>,
    user: UserId,
    channel: ChannelId,
    change: SeatChange,
) -> anyhow::Result<()> {
    let who = Occupant::of(user, channel);
    match change {
        // Back in that room already (left and rejoined): they keep their place.
        SeatChange::Ended if hub.voice_channel_of(user) == Some(channel) => Ok(()),
        SeatChange::Ended => {
            media.evict(&who).await?;
            older.ended(&who);
            data_left.remove(&who);
            Ok(())
        }
        // It has another one since, and whoever came by this one is out already.
        SeatChange::PlaceEnded if hub.has_place(user, channel) => Ok(()),
        SeatChange::PlaceEnded => media.evict(&who).await,
        SeatChange::Terminal if hub.seat_rights(user, channel).is_none() => {
            data_left.insert(who);
            Ok(())
        }
        SeatChange::Terminal => tell(media, hub, user, channel).await.map(drop),
        SeatChange::TakenBack => {
            let Some(seat) = hub.seat_rights(user, channel) else {
                return Ok(());
            };
            let (may, all) = (sources(seat.rights), every_source());
            // Their passes from before the restart may say anything.
            let less = !within(&all, &may);
            if less {
                older.hold(&who, &all, OffsetDateTime::now_utc());
            }
            // It may hold them to less than this, too, from before or since.
            let there = match media.in_room(&who.room).await {
                Ok(present) => present.into_iter().find(|p| p.who == who),
                Err(e) => {
                    tracing::warn!(error = %e, room = %who.room, identity = %who.identity, "looking at what someone back in a call may send failed");
                    None
                }
            };
            let (can, there) = there.map(|p| (p.may_send, p.connection)).unzip();
            let can = can.flatten().unwrap_or_else(MaySend::anything);
            let held = follow_rights(media, hub, (user, channel), &can, seat).await?;
            if less {
                older.told(&who, held.or(there));
            }
            Ok(())
        }
        SeatChange::Rights { before } => {
            // What holds now, which may be newer than this change. Without a seat its
            // end follows.
            let Some(seat) = hub.seat_rights(user, channel) else {
                return Ok(());
            };
            let may = sources(seat.rights);
            // Until they're first read the media server may allow anything, but no pass
            // was made for this seat: that takes reading them.
            let can = match before.map(sources) {
                Some(could) => {
                    if !within(&could, &may) {
                        older.hold(&who, &could, OffsetDateTime::now_utc());
                    }
                    could
                }
                None => every_source(),
            };
            // A terminal shared or stopped comes as a change of its own, unless it couldn't
            // be told then.
            let now = MaySend {
                sources: can.clone(),
                data: seat.shares_terminal || data_left.remove(&who),
            };
            let held = follow_rights(media, hub, (user, channel), &now, seat).await?;
            if !within(&can, &may) {
                // There already, by a pass from before the seat: from an earlier one, which
                // this server may have forgotten as it restarted.
                if before.is_none() && held.is_some() {
                    older.hold(&who, &can, OffsetDateTime::now_utc());
                }
                older.told(&who, held);
            }
            Ok(())
        }
    }
}

/// With a media service, take people out of a room whenever their seat there ends, have
/// it follow what they may send, end the passes that say more ([`OlderPasses`]), and
/// check every room against the seats now and then, which also retries what failed. All
/// in the background: whoever made the change never waits for the media server.
///
/// The checks begin once people still in a call from before a restart had their moment to
/// say so ([`restart::moment`]). Once `drained` is cancelled, what is left to follow is
/// carried out and the task returned (`None` without a media service) finishes.
pub fn spawn_follower(
    state: AppState,
    drained: CancellationToken,
) -> Option<tokio::task::JoinHandle<()>> {
    let media = state.media.clone()?;
    let (tx, changed) = mpsc::unbounded_channel();
    state.hub.on_seat_change(tx);
    // Checking every room may take a while on a slow media server: it runs on its own,
    // so changes to seats never wait behind it.
    let (checker, check_media): (_, Arc<dyn MediaBackend>) = (state.clone(), media.clone());
    tokio::spawn(async move {
        restart::moment(&checker, check_media.as_ref()).await;
        let mut check = tokio::time::interval(checker.config.media_reconcile);
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        check_rooms(&checker.shutdown, check, check_media.as_ref(), &checker.hub).await;
    });
    let older = state.older_passes.clone();
    older_passes::spawn_looker(state.clone(), media.clone(), older.clone());
    let follower = Follower {
        media,
        hub: state.hub.clone(),
        older,
    };
    Some(tokio::spawn(follower.follow(changed, drained)))
}

/// Check the rooms against the seats at every tick of `check`, until `stop`. That comes
/// first: a server stopping while people may still take their seats back leaves them where
/// they are, for the next one to wait for.
async fn check_rooms(
    stop: &CancellationToken,
    mut check: tokio::time::Interval,
    media: &dyn MediaBackend,
    hub: &Hub,
) {
    let mut suspects = Suspects::default();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => return,
            _ = check.tick() => {}
        }
        if let Err(e) = reconcile(media, hub, &mut suspects).await {
            tracing::warn!(error = %e, "checking media rooms against seats failed");
        }
    }
}

/// How many people's changes are carried out side by side. A lockdown may bring one for
/// everyone in every call, and a media server that hangs holds each up for a while.
const SIDE_BY_SIDE: usize = 8;

type Change = (UserId, ChannelId, SeatChange);

/// Has the media server follow each change to a seat ([`follow_seat`]).
#[derive(Clone)]
struct Follower {
    media: Arc<dyn MediaBackend>,
    hub: Arc<Hub>,
    older: Arc<OlderPasses>,
}

impl Follower {
    /// Carry out what `changed` brings, [`SIDE_BY_SIDE`] at once, until `drained`, and then
    /// what came before that. One person's changes go one at a time, in order.
    async fn follow(
        self,
        mut changed: mpsc::UnboundedReceiver<Change>,
        drained: CancellationToken,
    ) {
        let mut at_work = JoinSet::new();
        let lanes: Vec<_> = (0..SIDE_BY_SIDE)
            .map(|_| {
                let (tx, lane) = mpsc::unbounded_channel();
                at_work.spawn(self.clone().one_by_one(lane));
                tx
            })
            .collect();
        let follow = |change: Change| {
            let lane = change.0.as_uuid().as_u128() % SIDE_BY_SIDE as u128;
            // It ends only once this does.
            let _ = lanes[lane as usize].send(change);
        };
        loop {
            tokio::select! {
                () = drained.cancelled() => break,
                next = changed.recv() => match next {
                    Some(change) => follow(change),
                    None => break,
                },
            }
        }
        while let Ok(change) = changed.try_recv() {
            follow(change);
        }
        drop(lanes);
        while at_work.join_next().await.is_some() {}
    }

    async fn one_by_one(self, mut lane: mpsc::UnboundedReceiver<Change>) {
        let mut data_left = HashSet::new();
        while let Some((user, channel, change)) = lane.recv().await {
            let (media, hub, older) = (self.media.as_ref(), &self.hub, &self.older);
            let left = &mut data_left;
            let followed = follow_seat(media, hub, older, left, user, channel, change);
            if let Err(e) = followed.await {
                tracing::warn!(error = %e, %user, %channel, ?change, "making a media room follow a seat failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_pass_sends_what_the_rights_allow() {
        use MediaSource::*;
        let rights = |speak, share_screen, camera| MediaRights {
            join: true,
            speak,
            share_screen,
            camera,
            ..MediaRights::default()
        };
        let all = vec![
            Microphone,
            ScreenShare,
            ScreenShareAudio,
            Camera,
            SecondScreen,
        ];
        assert_eq!(sources(rights(true, true, true)), all);
        assert_eq!(sources(rights(true, false, false)), vec![Microphone]);
        assert_eq!(
            sources(rights(false, true, false)),
            vec![ScreenShare, SecondScreen],
            "someone who may not speak isn't heard through a share either"
        );
        assert_eq!(sources(rights(false, false, true)), vec![Camera]);
        assert!(sources(rights(false, false, false)).is_empty());
    }

    /// What `suspects` make of checks that found one person past their seat in these ways,
    /// one after another. `None`: they weren't there.
    fn checks(found: &[Option<&[Past]>]) -> Vec<bool> {
        let alice = Occupant::of(UserId::new(), ChannelId::new());
        let mut suspects = Suspects::default();
        let now = Instant::now();
        let check = |ways: &Option<&[Past]>| {
            let found = ways.iter().map(|ways| (alice.clone(), ways.to_vec()));
            !suspects.seen_twice(found.collect(), now).is_empty()
        };
        found.iter().map(check).collect()
    }

    const GAPS: [Past; 4] = [Past::Camera, Past::Shares, Past::Microphones, Past::Data];

    #[test]
    fn going_past_a_seat_twice_takes_someone_out_unless_a_gap_was_closed_in_between() {
        for past in [&GAPS[..], &[Past::Rights]].concat() {
            let so = Some(&[past][..]);
            let twice = checks(&[so, so, so]);
            assert_eq!(twice, [false, true, false], "{past:?}, then afresh");
            let missed = checks(&[so, None, so]);
            assert_eq!(missed, [false, false, true], "{past:?}, not there between");
            let between = checks(&[so, Some(&[]), so]);
            let again = past == Past::Rights;
            assert_eq!(between, [false, false, again], "{past:?}, in order between");
        }
    }

    #[test]
    fn gaps_of_different_kinds_dont_add_up() {
        let rights = Some(&[Past::Rights][..]);
        for gap in GAPS {
            let so = Some(&[gap][..]);
            assert_eq!(checks(&[rights, so]), [false; 2], "{gap:?} after rights");
            assert_eq!(checks(&[so, rights]), [false; 2], "{gap:?} before rights");
            let rights_again = checks(&[rights, so, Some(&[]), rights]);
            assert_eq!(
                rights_again,
                [false, false, false, true],
                "{gap:?} hides none"
            );
            for other in GAPS.into_iter().filter(|other| *other != gap) {
                let then = checks(&[so, Some(&[other])]);
                assert_eq!(then, [false; 2], "{gap:?}, then {other:?}");
                let both = checks(&[so, Some(&[other, gap])]);
                assert_eq!(both, [false, true], "{gap:?} went on beside {other:?}");
            }
        }
    }

    #[test]
    fn someone_past_their_seat_long_ago_starts_afresh() {
        let alice = Occupant::of(UserId::new(), ChannelId::new());
        let mut suspects = Suspects::default();
        let start = Instant::now();
        for at in [start, start + older_passes::LIVE_FOR] {
            let found = HashMap::from([(alice.clone(), vec![Past::Rights])]);
            assert!(suspects.seen_twice(found, at).is_empty());
        }
    }

    #[test]
    fn only_being_heard_again_takes_a_new_connection_on_apps_that_need_one() {
        use MediaSource::*;
        let all = SOURCES.map(|(s, _)| s);
        for republishes in [false, true] {
            let to = |can: &[MediaSource], may: &[MediaSource]| remedy(can, may, republishes);
            assert_eq!(to(&all, &all), None);
            assert_eq!(to(&[Camera, Microphone], &[Microphone, Camera]), None);
            assert_eq!(to(&all, &[]), Some(Remedy::Restrict));
            assert_eq!(to(&all, &[ScreenShare]), Some(Remedy::Restrict));
            assert_eq!(to(&[Microphone], &all), Some(Remedy::Restrict));
            let heard_again = match republishes {
                true => Remedy::Restrict,
                false => Remedy::Reconnect,
            };
            assert_eq!(to(&[], &all), Some(heard_again));
            assert_eq!(to(&[ScreenShare], &[Microphone]), Some(heard_again));
        }
    }

    #[test]
    fn only_our_names_make_a_seat() {
        let (user, channel) = (UserId::new(), ChannelId::new());
        assert_eq!(Occupant::of(user, channel).seat(), Some((user, channel)));
        let theirs = Occupant {
            room: "lobby".into(),
            identity: user.to_string(),
        };
        assert_eq!(theirs.seat(), None);
    }

    #[test]
    fn a_credential_never_prints_its_token() {
        let c = Credential {
            url: "wss://m".into(),
            token: "hunter2-token".into(),
        };
        assert!(!format!("{c:?}").contains("hunter2"));
    }

    /// A media server that takes a while to take someone out.
    #[derive(Debug, Default)]
    struct Slow {
        now: AtomicUsize,
        most_at_once: AtomicUsize,
        looked: AtomicUsize,
        done: Mutex<Vec<Occupant>>,
    }

    impl MediaBackend for Slow {
        fn engine(&self) -> MediaEngine {
            MediaEngine::LiveKit
        }

        fn admit(&self, _: &Pass) -> Credential {
            unreachable!("nobody joins")
        }

        fn admit_speaker(&self, _: &SpeakerPass) -> Credential {
            unreachable!("nor a bot")
        }

        fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>> {
            self.looked.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(Vec::new()) })
        }

        fn restrict<'a>(
            &'a self,
            _: &'a Occupant,
            _: &'a MaySend,
        ) -> BoxFuture<'a, anyhow::Result<Option<Connection>>> {
            Box::pin(async { Ok(None) })
        }

        fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async move {
                let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
                self.most_at_once.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                self.now.fetch_sub(1, Ordering::SeqCst);
                self.done.lock().unwrap().push(who.clone());
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn a_server_that_is_stopping_checks_no_rooms_any_more() {
        let (media, hub) = (Slow::default(), Hub::new(1));
        let stop = CancellationToken::new();
        stop.cancel();
        // A check is due as well, each time.
        for _ in 0..32 {
            let check = tokio::time::interval(Duration::from_secs(60));
            tokio::time::sleep(Duration::from_millis(5)).await;
            check_rooms(&stop, check, &media, &hub).await;
        }
        assert_eq!(media.looked.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn many_changes_go_side_by_side_and_one_persons_in_order() {
        let media = Arc::new(Slow::default());
        let follower = Follower {
            media: media.clone(),
            hub: Arc::new(Hub::new(1)),
            older: Arc::default(),
        };
        let (tx, changed) = mpsc::unbounded_channel();
        let drained = CancellationToken::new();
        let following = tokio::spawn(follower.follow(changed, drained.clone()));
        let people: Vec<_> = (0..40).map(|_| UserId::new()).collect();
        let rooms = [ChannelId::new(), ChannelId::new()];
        for room in rooms {
            for user in &people {
                tx.send((*user, room, SeatChange::Ended)).unwrap();
            }
        }
        let all = async {
            while media.done.lock().unwrap().len() < people.len() * rooms.len() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), all)
            .await
            .unwrap();
        let most = media.most_at_once.load(Ordering::SeqCst);
        assert!((2..=SIDE_BY_SIDE).contains(&most), "{most} at once");
        let done = media.done.lock().unwrap().clone();
        for user in people {
            let left = done.iter().filter(|who| who.identity == user.to_string());
            let left: Vec<_> = left.map(|who| who.room.clone()).collect();
            assert_eq!(left, rooms.map(|room| room.to_string()));
        }
        drained.cancel();
        following.await.unwrap();
    }
}
