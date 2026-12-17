//! Voice from the client (M2a slice 1): who is in the voice channels you can see, and
//! your own seat and mute/deafen choice. Held in memory only, like presence: it is
//! ephemeral, and unknown while disconnected (a reconnect brings a fresh snapshot).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::{JoinVoiceRequest, MediaGrantDto, UpdateVoiceRequest, VoiceStateDto};
use yapp_protocol::share::{ShareKind, StartShareRequest};

use crate::client::{ClientEvent, ClientHandle, ConnectionState};
use crate::engine::Shared;
use crate::error::ClientError;

/// The pass from joining is fetched afresh instead when it has less than this left
/// (passes last a minute).
const PASS_MARGIN: time::Duration = time::Duration::seconds(10);

/// The preferences behind push-to-talk, kept per device.
const INPUT_KEY: &str = "voice.input";
const TALK_KEY_KEY: &str = "voice.push_to_talk_key";

/// When your microphone sends while you hold a seat on this device and aren't muted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VoiceInput {
    /// Always.
    #[default]
    Open,
    /// Only while the push-to-talk key is held.
    PushToTalk,
}

impl VoiceInput {
    fn name(self) -> &'static str {
        match self {
            VoiceInput::Open => "open",
            VoiceInput::PushToTalk => "push_to_talk",
        }
    }
}

/// Whether the microphone sends: the seat is on this device (`here`), you aren't muted
/// or deafened, and the mode allows it (push-to-talk needs the key `held`).
pub(crate) fn mic_open(here: bool, choice: VoiceChoice, input: VoiceInput, held: bool) -> bool {
    let unmuted = !choice.self_mute && !choice.self_deaf;
    let allowed = match input {
        VoiceInput::Open => true,
        VoiceInput::PushToTalk => held,
    };
    here && unmuted && allowed
}

/// Your mute and deafen choice. It's kept while you're out of voice and applies when you
/// join; deafened also shows you as muted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoiceChoice {
    pub self_mute: bool,
    pub self_deaf: bool,
}

impl ClientHandle {
    /// Who is in `channel`'s voice room, ordered by user id; empty when unknown. For a
    /// direct or group conversation, who is in its call.
    pub fn voice_in(&self, channel: ChannelId) -> Vec<VoiceStateDto> {
        self.shared.voice.in_channel(channel)
    }

    /// The voice channel you're in (from any of your devices), if known.
    pub fn my_voice_channel(&self) -> Option<ChannelId> {
        self.shared
            .voice
            .of(self.shared.user.id)
            .map(|s| s.channel_id)
    }

    /// A person's name and picture, if this device knows them. Someone in voice who
    /// isn't known yet is looked up; [`ClientEvent::VoiceChanged`] follows.
    pub fn known_user(&self, user: UserId) -> Option<yapp_protocol::http::UserDto> {
        if user == self.shared.user.id {
            return Some(self.user());
        }
        self.shared.cache.user(user).ok().flatten()
    }

    /// The voice channel whose seat this device holds. Audio connects only then: your
    /// seat may be on another of your devices ([`Self::my_voice_channel`] is where it
    /// is on any). Kept through a dropped connection, as the server holds the seat.
    pub fn voice_here(&self) -> Option<ChannelId> {
        self.shared.voice.here()
    }

    /// Whether who is in voice ([`Self::voice_in`]) is known: online, with the seat
    /// snapshot of this connection in. While it isn't, nobody appears to be anywhere.
    pub fn voice_known(&self) -> bool {
        self.connection() == ConnectionState::Online && self.shared.voice.seats_known()
    }

    /// When the microphone sends, as chosen on this device.
    pub fn voice_input(&self) -> VoiceInput {
        voice_input(&self.shared)
    }

    /// Also lets go of the push-to-talk key: its key-up may now be ignored.
    pub async fn set_voice_input(&self, input: VoiceInput) -> Result<(), ClientError> {
        self.shared.cache.set_pref(INPUT_KEY, input.name()).await?;
        self.shared.voice.set_talking(false);
        self.voice_changed();
        Ok(())
    }

    /// The push-to-talk key, in the app's own notation (the client only keeps it).
    pub fn push_to_talk_key(&self) -> Option<String> {
        let stored = self.shared.cache.pref(TALK_KEY_KEY).ok().flatten();
        stored.filter(|k| !k.is_empty())
    }

    /// Set the push-to-talk key, or clear it with `None`.
    pub async fn set_push_to_talk_key(&self, key: Option<&str>) -> Result<(), ClientError> {
        let key = key.unwrap_or_default();
        self.shared.cache.set_pref(TALK_KEY_KEY, key).await?;
        // The old key's release would no longer count.
        self.shared.voice.set_talking(false);
        self.voice_changed();
        Ok(())
    }

    /// The push-to-talk key went down (`true`) or up.
    pub fn set_talking(&self, held: bool) {
        if self.shared.voice.set_talking(held) {
            self.voice_changed();
        }
    }

    /// Whether the microphone should send now: the audio connection follows this.
    pub fn mic_open(&self) -> bool {
        mic_open_now(&self.shared)
    }

    pub fn voice_choice(&self) -> VoiceChoice {
        self.shared.voice.choice()
    }

    /// Join `channel`'s voice room from this device, leaving any other. Needs a gateway
    /// connection. In a direct or group conversation this joins its call, or starts it
    /// and rings everyone else there; answering a call that rings you is joining it
    /// (see [`ClientHandle::incoming_calls`]). Starting calls is rate-limited
    /// (`ClientError::RateLimited`), and one-to-one with someone blocked either way is
    /// `ClientError::Forbidden`.
    pub async fn join_voice(&self, channel: ChannelId) -> Result<(), ClientError> {
        let choice = self.voice_choice();
        let req = JoinVoiceRequest {
            self_mute: choice.self_mute,
            self_deaf: choice.self_deaf,
        };
        // The seat can reach us from the gateway before this answer does; the call waits
        // for the pass that comes with it instead of fetching another.
        let joining = Joining::start(&self.shared, channel);
        // Joining again is also how you ask a call that couldn't open the microphone to
        // try again.
        self.shared.calls.want_retry();
        let joined = self.shared.api.join_voice(channel, &req).await?;
        let states = joined.states;
        learn_unknown(&self.shared, states.iter().map(|s| s.user_id));
        self.shared.voice.joined_room(
            self.shared.user.id,
            channel,
            states,
            joined.media,
            joining.ticket,
        );
        self.voice_changed();
        Ok(())
    }

    /// A pass into the media room of the seat this device holds, for the audio
    /// connection only: never log or show it. `None` without a seat here or a media
    /// service. The pass from joining is used once, right after; later ones come from
    /// the server, which checks the seat is still this device's (a pass for a seat that
    /// moved to another device would knock that device out of the room). With a call
    /// engine ([`crate::ClientConfig::call_engine`]) client-core connects with these
    /// itself; apps don't need to ask.
    pub async fn media_grant(&self) -> Result<Option<MediaGrantDto>, ClientError> {
        media_grant(&self.shared).await
    }

    /// Leave voice. This device hangs up at once, before the server is told: the
    /// microphone never waits on our server. If the server can't be told (an error),
    /// you're still out on this device, and a seat it goes on reporting here doesn't
    /// bring the call back; others may see you in the room until a leave gets through,
    /// so the app should offer to try again.
    pub async fn leave_voice(&self) -> Result<(), ClientError> {
        let me = self.shared.user.id;
        self.shared.voice.leave_here(me);
        self.voice_changed();
        self.shared.api.leave_voice().await?;
        // A frame sent before the server took the leave may have shown us again.
        self.shared.voice.left(me);
        self.voice_changed();
        Ok(())
    }

    pub async fn set_self_mute(&self, self_mute: bool) -> Result<(), ClientError> {
        self.set_choice(VoiceChoice {
            self_mute,
            ..self.voice_choice()
        })
        .await
    }

    pub async fn set_self_deaf(&self, self_deaf: bool) -> Result<(), ClientError> {
        self.set_choice(VoiceChoice {
            self_deaf,
            ..self.voice_choice()
        })
        .await
    }

    /// Keep `choice`, and tell the server if you're in voice. Going quieter (muting,
    /// deafening) acts on the call at once and stays even if the server can't be told;
    /// going louder waits until the server has it, so you never send while others are
    /// shown you muted.
    async fn set_choice(&self, choice: VoiceChoice) -> Result<(), ClientError> {
        let me = self.shared.user.id;
        let before = self.voice_choice();
        let quieter = VoiceChoice {
            self_mute: before.self_mute || choice.self_mute,
            self_deaf: before.self_deaf || choice.self_deaf,
        };
        // Until the server answers, its word on the seat may be older than this change.
        let hold = (quieter != before).then(|| self.shared.voice.hold_quiet());
        if quieter != before {
            self.shared.voice.set_choice(me, quieter);
            self.voice_changed();
        }
        if self.my_voice_channel().is_some() || self.voice_here().is_some() {
            let req = UpdateVoiceRequest {
                self_mute: Some(choice.self_mute),
                self_deaf: Some(choice.self_deaf),
            };
            self.shared.api.update_voice(&req).await?;
        }
        drop(hold);
        if choice != quieter {
            self.shared.voice.set_choice(me, choice);
            self.voice_changed();
        }
        Ok(())
    }

    /// Tell the server this device started sharing, or switched to sharing `kind` (a
    /// window or a screen, when known). Everyone in the call sees it in your voice state
    /// ([`VoiceStateDto::sharing`]) until you stop or leave; your own devices see it when
    /// the server says so. Only the device holding your seat may (`NotFound` otherwise),
    /// and only where you may share (`Forbidden`). This only says it: the call engine
    /// publishes the share, within what the media pass allows.
    pub async fn start_sharing(&self, kind: Option<ShareKind>) -> Result<(), ClientError> {
        self.shared
            .api
            .start_share(&StartShareRequest { kind })
            .await?;
        Ok(())
    }

    /// Tell the server this device stopped sharing. Fine if it wasn't.
    pub async fn stop_sharing(&self) -> Result<(), ClientError> {
        self.shared.api.stop_share().await?;
        Ok(())
    }

    fn voice_changed(&self) {
        let _ = self.shared.events.send(ClientEvent::VoiceChanged);
        crate::declines::recheck(&self.shared);
    }
}

/// A join waiting for the server's answer. However the wait ends (answered, failed, or
/// the caller gave up on it), the call stops waiting for its pass.
struct Joining<'a> {
    sh: &'a Shared,
    channel: ChannelId,
    ticket: JoinTicket,
}

impl<'a> Joining<'a> {
    fn start(sh: &'a Shared, channel: ChannelId) -> Self {
        let ticket = sh.voice.begin_join(channel);
        Joining {
            sh,
            channel,
            ticket,
        }
    }
}

impl Drop for Joining<'_> {
    fn drop(&mut self) {
        // Answered: `joined_room` has already cleared it, and announced the seat.
        if self.sh.voice.joining() == Some(self.channel) {
            self.sh.voice.set_joining(None);
            let _ = self.sh.events.send(ClientEvent::VoiceChanged);
        }
    }
}

/// When the microphone sends, as chosen on this device.
fn voice_input(sh: &Shared) -> VoiceInput {
    let stored = sh.cache.pref(INPUT_KEY).ok().flatten();
    match stored.as_deref() {
        Some(name) if name == VoiceInput::PushToTalk.name() => VoiceInput::PushToTalk,
        _ => VoiceInput::Open,
    }
}

/// Whether the microphone should send now ([`mic_open`] with this device's state).
pub(crate) fn mic_open_now(sh: &Shared) -> bool {
    let here = sh.voice.here().is_some();
    mic_open(here, sh.voice.choice(), voice_input(sh), sh.voice.talking())
}

/// See [`ClientHandle::media_grant`].
pub(crate) async fn media_grant(sh: &Shared) -> Result<Option<MediaGrantDto>, ClientError> {
    let Some(channel) = sh.voice.here() else {
        return Ok(None);
    };
    let soon = time::OffsetDateTime::now_utc() + PASS_MARGIN;
    if let Some(pass) = sh.voice.take_pass()
        && pass.room == channel.to_string()
        && pass.expires_at > soon
    {
        return Ok(Some(pass));
    }
    match sh.api.voice_media_token().await {
        Ok(pass) => Ok(Some(pass)),
        // The seat is on another device, or there's no media service.
        Err(e) => match ClientError::from(e) {
            ClientError::NotFound => Ok(None),
            e => Err(e),
        },
    }
}

/// Look up the people among `users` this device doesn't know yet, in the background:
/// their names and pictures go into the cache, then [`ClientEvent::VoiceChanged`]. Voice
/// channels are workspace channels, so everyone in one is among the people you can
/// message. One lookup at a time; someone who turns up meanwhile gets a second round.
/// Each person is tried once per connection, so someone the lookup doesn't return
/// can't cause a request per frame.
pub(crate) fn learn_unknown(sh: &Arc<Shared>, users: impl IntoIterator<Item = UserId>) {
    let unknown: Vec<UserId> = users
        .into_iter()
        .filter(|u| *u != sh.user.id && matches!(sh.cache.user(*u), Ok(None)))
        .collect();
    if !sh.voice.want_lookup(&unknown) {
        return;
    }
    let sh = sh.clone();
    tokio::spawn(async move {
        loop {
            match sh.api.people().await {
                Ok(people) => {
                    for person in people {
                        if let Err(e) = sh.cache.store_user(person).await {
                            tracing::warn!(error = %e, "storing a person failed");
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "looking up people in voice failed"),
            }
            let again = sh.voice.lookup_done();
            let _ = sh.events.send(ClientEvent::VoiceChanged);
            if !again {
                break;
            }
        }
    });
}

/// Which join an answer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JoinTicket {
    /// `State::here_changes` when the join began.
    here_changes: u64,
    /// `State::connections` when the join began.
    connection: u64,
}

#[derive(Default)]
pub(crate) struct Voices {
    inner: Mutex<State>,
}

/// The lookup of unknown people ([`learn_unknown`]).
#[derive(Default)]
struct Lookup {
    running: bool,
    /// Someone new turned up while it ran.
    again: bool,
    tried: HashSet<UserId>,
}

#[derive(Default)]
struct State {
    seats: HashMap<UserId, VoiceStateDto>,
    choice: VoiceChoice,
    lookup: Lookup,
    /// The pass that came with joining from this device, until used.
    pass: Option<MediaGrantDto>,
    /// A join from this device is waiting for the server's answer.
    joining: Option<ChannelId>,
    /// `connections` when that join began.
    joining_on: u64,
    /// Counts changes to `here`. A join's answer may arrive after the gateway already
    /// said where the seat is (and where it went next); it seats us only if `here`
    /// hasn't changed since the join began. A connection's seat snapshot that can't be
    /// newer than the join doesn't count as a change (see [`Voices::set_here`]).
    here_changes: u64,
    /// The room this device left while the server may not know yet (the leave is on
    /// its way, or failed). The server's word that the seat is still there doesn't
    /// bring it back; its word that the seat is gone, or joining again, ends this.
    left: Option<ChannelId>,
    /// A pass for this seat was already asked for. The seat can reach us (from the
    /// gateway) before the join's answer does, and the call may fetch its own pass
    /// meanwhile; the join's pass is then stale, and kept it would be used for a later
    /// reconnect, after a removal may have voided it.
    pass_spent: bool,
    /// The voice channel whose seat this device holds.
    here: Option<ChannelId>,
    /// Counts the gateway's `ready`s, naming the connection now up (or last up).
    connections: u64,
    /// That connection's seat snapshot hasn't come yet. The server takes it after
    /// `ready`, and every seat change after `ready` follows it as a seat word of its own.
    snapshot_due: bool,
    /// The seat was taken by a join begun after that `ready` and answered before the
    /// snapshot came. The answer and the gateway travel apart, so the snapshot may be
    /// older than the join; it is skipped (the join's own seat word follows it).
    joined_before_snapshot: bool,
    /// The push-to-talk key is held.
    talking: bool,
    /// `seats` came from a snapshot and has been kept up to date since; off while
    /// disconnected and until the next connection's snapshot.
    seats_known: bool,
    /// Quieter choices from this device still waiting for the server's answer
    /// ([`Voices::hold_quiet`]).
    quiet_holds: u32,
}

impl Voices {
    pub(crate) fn talking(&self) -> bool {
        self.lock().talking
    }

    /// Returns whether it changed.
    pub(crate) fn set_talking(&self, held: bool) -> bool {
        std::mem::replace(&mut self.lock().talking, held) != held
    }

    pub(crate) fn here(&self) -> Option<ChannelId> {
        self.lock().here
    }

    /// Where this device's seat is; a pass for anywhere else is no use any more, and a
    /// push-to-talk key held for another seat is let go.
    pub(crate) fn set_here(&self, here: Option<ChannelId>) {
        let mut state = self.lock();
        let snapshot = std::mem::take(&mut state.snapshot_due);
        if snapshot && std::mem::take(&mut state.joined_before_snapshot) {
            return;
        }
        if here.is_some() && here == state.left {
            return;
        }
        state.left = None;
        // A join begun after this connection's `ready` reached the server after the
        // connection did, so its own seat word, and every change after it, is queued
        // behind this snapshot: the snapshot can't be newer than all of them, and
        // doesn't make the join's answer stale.
        let joined_since_ready = state.joining.is_some() && state.joining_on == state.connections;
        if !(snapshot && joined_since_ready) {
            state.here_changes += 1;
        }
        if state.here != here {
            state.talking = false;
            state.pass_spent = false;
        }
        state.here = here;
        let room = here.map(|c| c.to_string());
        if state
            .pass
            .as_ref()
            .is_some_and(|p| Some(&p.room) != room.as_ref())
        {
            state.pass = None;
        }
    }

    pub(crate) fn joining(&self) -> Option<ChannelId> {
        self.lock().joining
    }

    /// The gateway said `ready`: its seat snapshot is next.
    pub(crate) fn connected(&self) {
        let mut state = self.lock();
        state.connections += 1;
        state.snapshot_due = true;
        state.joined_before_snapshot = false;
    }

    pub(crate) fn set_joining(&self, channel: Option<ChannelId>) {
        self.lock().joining = channel;
    }

    /// A join of `channel` from this device starts; hand its answer the ticket.
    pub(crate) fn begin_join(&self, channel: ChannelId) -> JoinTicket {
        let mut state = self.lock();
        state.joining = Some(channel);
        state.joining_on = state.connections;
        JoinTicket {
            here_changes: state.here_changes,
            connection: state.connections,
        }
    }

    /// You left voice: out at once on this device, whatever the server says until it
    /// lets go of the seat (see `State::left`).
    pub(crate) fn leave_here(&self, me: UserId) {
        let mut state = self.lock();
        state.left = state.here.or(state.joining);
        state.joining = None;
        state.here = None;
        state.here_changes += 1;
        state.pass = None;
        state.talking = false;
        state.seats.remove(&me);
    }

    /// The join's pass, if still unused; from now on this seat's passes come from the
    /// server.
    pub(crate) fn take_pass(&self) -> Option<MediaGrantDto> {
        let mut state = self.lock();
        state.pass_spent = true;
        state.pass.take()
    }

    pub(crate) fn in_channel(&self, channel: ChannelId) -> Vec<VoiceStateDto> {
        let mut states: Vec<_> = self
            .lock()
            .seats
            .values()
            .filter(|s| s.channel_id == channel)
            .copied()
            .collect();
        states.sort_by_key(|s| s.user_id);
        states
    }

    pub(crate) fn of(&self, user: UserId) -> Option<VoiceStateDto> {
        self.lock().seats.get(&user).copied()
    }

    pub(crate) fn choice(&self) -> VoiceChoice {
        self.lock().choice
    }

    /// A fresh snapshot replaces everything we knew. Your own seat in it (taken on any
    /// device) also sets your choice, so this device's buttons match.
    pub(crate) fn replace(&self, me: UserId, states: Vec<VoiceStateDto>) {
        let mut state = self.lock();
        state.seats = states.into_iter().map(|s| (s.user_id, s)).collect();
        state.seats_known = true;
        state.adopt_mine(me);
    }

    /// Someone joined or changed: replaces what we held for them.
    pub(crate) fn joined(&self, me: UserId, seat: VoiceStateDto) {
        let mut state = self.lock();
        state.seats.insert(seat.user_id, seat);
        state.adopt_mine(me);
    }

    /// `user` left `channel` (a later join elsewhere may already be held: keep that).
    pub(crate) fn left_channel(&self, user: UserId, channel: ChannelId) {
        let mut state = self.lock();
        if state
            .seats
            .get(&user)
            .is_some_and(|s| s.channel_id == channel)
        {
            state.seats.remove(&user);
        }
    }

    /// We joined `channel` from this device: `states` is everyone there now, and `pass`
    /// came with it. The seat is ours here unless the gateway has said otherwise since
    /// the join began (`ticket`): its word is the later one. The pass is kept for the
    /// call unless the call already asked for one for this seat.
    pub(crate) fn left(&self, user: UserId) {
        self.lock().seats.remove(&user);
    }

    pub(crate) fn joined_room(
        &self,
        me: UserId,
        channel: ChannelId,
        states: Vec<VoiceStateDto>,
        pass: Option<MediaGrantDto>,
        ticket: JoinTicket,
    ) {
        let mut state = self.lock();
        state.joining = None;
        // Left meanwhile, or moved on: the ticket is stale and this changes nothing.
        if state.here_changes == ticket.here_changes {
            state.left = None;
            if state.here != Some(channel) {
                state.talking = false;
                state.pass_spent = false;
            }
            state.here = Some(channel);
            state.here_changes += 1;
            state.joined_before_snapshot =
                state.snapshot_due && ticket.connection == state.connections;
        }
        state.pass = if state.here == Some(channel) && !state.pass_spent {
            pass
        } else {
            None
        };
        state
            .seats
            .retain(|user, s| s.channel_id != channel && *user != me);
        state
            .seats
            .extend(states.into_iter().map(|s| (s.user_id, s)));
    }

    /// A quieter choice from this device is on its way to the server: until the
    /// returned hold is dropped (answered, failed or given up), the server's word on
    /// your seat may make you quieter here but never louder.
    pub(crate) fn hold_quiet(&self) -> QuietHold<'_> {
        self.lock().quiet_holds += 1;
        QuietHold { voices: self }
    }

    pub(crate) fn set_choice(&self, me: UserId, choice: VoiceChoice) {
        let mut state = self.lock();
        state.choice = choice;
        if let Some(seat) = state.seats.get_mut(&me) {
            seat.self_mute = choice.self_mute || choice.self_deaf;
            seat.self_deaf = choice.self_deaf;
        }
    }

    /// Disconnected: we no longer know who is where. Returns whether anything changed.
    /// Whether to start a lookup for `unknown`: not for people already tried, and not
    /// while one runs (that one goes again instead).
    pub(crate) fn want_lookup(&self, unknown: &[UserId]) -> bool {
        let mut state = self.lock();
        let lookup = &mut state.lookup;
        let mut new = false;
        for user in unknown {
            new |= lookup.tried.insert(*user);
        }
        if !new {
            return false;
        }
        if lookup.running {
            lookup.again = true;
            return false;
        }
        lookup.running = true;
        true
    }

    /// A lookup finished: returns whether to go again.
    pub(crate) fn lookup_done(&self) -> bool {
        let mut state = self.lock();
        let lookup = &mut state.lookup;
        if std::mem::take(&mut lookup.again) {
            return true;
        }
        lookup.running = false;
        false
    }

    /// Whether the seats held are the server's word: a snapshot came since the
    /// connection last dropped.
    pub(crate) fn seats_known(&self) -> bool {
        self.lock().seats_known
    }

    pub(crate) fn forget(&self) -> bool {
        let mut state = self.lock();
        // A new connection may bring people we couldn't find before.
        state.lookup.tried.clear();
        let had = !state.seats.is_empty();
        state.seats.clear();
        state.seats_known = false;
        had
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl State {
    /// The server's word on your seat wins over what this device last chose (you may
    /// have changed it on another device). Mute shown while deafened isn't a choice.
    /// While a quieter choice from here is unanswered, that word may be from before it:
    /// it can make you quieter, never louder (a mute pressed right after joining stays).
    fn adopt_mine(&mut self, me: UserId) {
        let held = self.quiet_holds > 0;
        let Some(seat) = self.seats.get_mut(&me) else {
            return;
        };
        let self_mute = if seat.self_deaf {
            self.choice.self_mute
        } else {
            seat.self_mute
        };
        let mut choice = VoiceChoice {
            self_mute,
            self_deaf: seat.self_deaf,
        };
        if held {
            choice.self_mute |= self.choice.self_mute;
            choice.self_deaf |= self.choice.self_deaf;
            seat.self_mute = choice.self_mute || choice.self_deaf;
            seat.self_deaf = choice.self_deaf;
        }
        self.choice = choice;
    }
}

/// See [`Voices::hold_quiet`].
pub(crate) struct QuietHold<'a> {
    voices: &'a Voices,
}

impl Drop for QuietHold<'_> {
    fn drop(&mut self) {
        let mut state = self.voices.lock();
        state.quiet_holds = state.quiet_holds.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_microphone_opens_only_here_unmuted_and_when_the_mode_says() {
        let open = VoiceChoice::default();
        let muted = VoiceChoice {
            self_mute: true,
            self_deaf: false,
        };
        let deaf = VoiceChoice {
            self_mute: false,
            self_deaf: true,
        };
        use VoiceInput::{Open, PushToTalk};
        assert!(mic_open(true, open, Open, false));
        assert!(!mic_open(false, open, Open, true), "the seat is elsewhere");
        assert!(!mic_open(true, muted, Open, true));
        assert!(!mic_open(true, deaf, Open, true), "deafened mutes too");
        assert!(!mic_open(true, open, PushToTalk, false), "key up");
        assert!(mic_open(true, open, PushToTalk, true), "key held");
        assert!(!mic_open(true, muted, PushToTalk, true), "mute wins");
    }

    fn seat(user: UserId, channel: ChannelId, mute: bool, deaf: bool) -> VoiceStateDto {
        VoiceStateDto {
            user_id: user,
            channel_id: channel,
            self_mute: mute,
            self_deaf: deaf,
            sharing: None,
        }
    }

    #[test]
    fn your_seat_from_another_device_sets_the_choice_here() {
        let (me, other, room) = (UserId::new(), UserId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.joined(me, seat(other, room, true, false));
        assert_eq!(
            voices.choice(),
            VoiceChoice::default(),
            "others' seats don't"
        );

        voices.joined(me, seat(me, room, true, false));
        assert_eq!(
            voices.choice(),
            VoiceChoice {
                self_mute: true,
                self_deaf: false
            }
        );
        voices.set_choice(
            me,
            VoiceChoice {
                self_mute: false,
                self_deaf: false,
            },
        );
        // Deafened shows as muted; that isn't a choice to mute.
        voices.replace(me, vec![seat(me, room, true, true)]);
        assert_eq!(
            voices.choice(),
            VoiceChoice {
                self_mute: false,
                self_deaf: true
            }
        );
    }

    /// Muting right after joining: the join's own seat word (unmuted) can arrive after
    /// the mute. While the mute is unanswered it can't unmute you; it may still make you
    /// quieter. Once answered, the server's word on your seat is yours again.
    #[test]
    fn an_unanswered_mute_holds_against_an_older_seat() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        let muted = VoiceChoice {
            self_mute: true,
            self_deaf: false,
        };
        voices.set_choice(me, muted);
        let hold = voices.hold_quiet();
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), muted, "not unmuted by the older word");
        assert!(voices.of(me).unwrap().self_mute, "nor shown unmuted");
        voices.replace(me, vec![seat(me, room, false, false)]);
        assert_eq!(voices.choice(), muted, "nor by a snapshot");

        voices.joined(me, seat(me, room, true, true));
        let deaf = VoiceChoice {
            self_mute: true,
            self_deaf: true,
        };
        assert_eq!(voices.choice(), deaf, "quieter still counts");

        drop(hold);
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(
            voices.choice(),
            VoiceChoice::default(),
            "answered: the server's word"
        );
    }

    #[test]
    fn the_seat_leaving_this_device_lets_go_of_the_key() {
        let (room, other) = (ChannelId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.set_here(Some(room));
        voices.set_talking(true);
        voices.set_here(Some(room));
        assert!(voices.talking(), "the same seat: still held");
        voices.set_here(Some(other));
        assert!(!voices.talking(), "moved to another room");
        voices.set_talking(true);
        voices.set_here(None);
        assert!(!voices.talking(), "moved to another device");
    }

    fn pass(room: ChannelId) -> MediaGrantDto {
        MediaGrantDto {
            engine: yapp_protocol::http::MediaEngine::LiveKit,
            url: "wss://media.example.test".into(),
            room: room.to_string(),
            token: "join".into(),
            expires_at: time::OffsetDateTime::now_utc() + time::Duration::minutes(1),
            sources: vec![yapp_protocol::share::MediaSource::Microphone],
        }
    }

    #[test]
    fn a_joins_pass_arriving_after_the_call_asked_for_one_is_dropped() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        // The seat arrives from the gateway first; the call asks for a pass at once.
        let ticket = voices.begin_join(room);
        voices.set_here(Some(room));
        assert!(voices.take_pass().is_none());
        voices.joined_room(me, room, Vec::new(), Some(pass(room)), ticket);
        assert!(
            voices.take_pass().is_none(),
            "stale: the call fetched its own"
        );

        // Leaving and joining again starts afresh.
        voices.set_here(None);
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, Vec::new(), Some(pass(room)), ticket);
        assert_eq!(voices.take_pass().map(|p| p.token).as_deref(), Some("join"));
    }

    #[test]
    fn a_join_answered_after_the_seat_moved_on_doesnt_bring_it_back() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        let ticket = voices.begin_join(room);
        // The gateway says the seat is here, then (another device joined) that it isn't;
        // only then does the join's own answer arrive.
        voices.set_here(Some(room));
        voices.set_here(None);
        voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
        assert_eq!(voices.here(), None, "the gateway's later word stands");

        // Answered before the gateway said anything: the answer seats us.
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, Vec::new(), None, ticket);
        assert_eq!(voices.here(), Some(room));
    }

    #[test]
    fn who_is_in_voice_is_known_from_a_snapshot_until_the_connection_drops() {
        let me = UserId::new();
        let voices = Voices::default();
        assert!(!voices.seats_known(), "not before the first snapshot");
        voices.connected();
        assert!(!voices.seats_known(), "`ready` alone isn't the snapshot");
        voices.replace(me, Vec::new());
        assert!(voices.seats_known());
        voices.forget();
        assert!(!voices.seats_known(), "forgotten while disconnected");
        voices.connected();
        voices.replace(me, Vec::new());
        assert!(voices.seats_known(), "the reconnect's snapshot");
    }

    #[test]
    fn a_connections_seat_snapshot_older_than_a_join_doesnt_undo_it() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.connected();
        // Joined right after `ready`: the answer comes before the connection's seat
        // snapshot, which the server took before the join.
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, Vec::new(), None, ticket);
        voices.set_here(None);
        assert_eq!(voices.here(), Some(room), "the snapshot is older");
        // The join's own seat word follows it; later words count as ever.
        voices.set_here(Some(room));
        voices.set_here(None);
        assert_eq!(voices.here(), None, "moved on since");

        // A join begun while reconnecting may be older than the next connection's
        // snapshot: that snapshot counts.
        let ticket = voices.begin_join(room);
        voices.connected();
        voices.joined_room(me, room, Vec::new(), None, ticket);
        voices.set_here(None);
        assert_eq!(voices.here(), None);

        // Nor does one that comes before the answer: the join came after `ready`, so its
        // own seat word, and any change after it, is still on its way behind it.
        voices.connected();
        let ticket = voices.begin_join(room);
        voices.set_here(None);
        voices.joined_room(me, room, Vec::new(), Some(pass(room)), ticket);
        assert_eq!(voices.here(), Some(room), "the answer seats us");
        assert!(voices.take_pass().is_some(), "with the join's pass");
        voices.set_here(Some(room));
        voices.set_here(None);
        assert_eq!(voices.here(), None, "later words count as ever");

        // Words after the snapshot still come first if they come first.
        voices.connected();
        let ticket = voices.begin_join(room);
        voices.set_here(None);
        voices.set_here(Some(room));
        voices.set_here(None);
        voices.joined_room(me, room, Vec::new(), None, ticket);
        assert_eq!(voices.here(), None, "moved on before the answer came");

        // A join begun before this connection's `ready` may be older than its snapshot.
        let ticket = voices.begin_join(room);
        voices.connected();
        voices.set_here(None);
        voices.joined_room(me, room, Vec::new(), None, ticket);
        assert_eq!(voices.here(), None, "that snapshot counts");
    }

    #[test]
    fn after_leaving_here_the_seat_comes_back_only_by_joining() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
        voices.leave_here(me);
        assert_eq!(voices.here(), None);
        // The server didn't hear the leave (or hadn't yet): a reconnect says the seat
        // is still here. The call must not come back for it.
        voices.set_here(Some(room));
        assert_eq!(voices.here(), None, "still left, on this device");
        // Leaving while a join is on its way: its answer doesn't seat us either.
        let ticket = voices.begin_join(room);
        voices.leave_here(me);
        voices.joined_room(me, room, Vec::new(), None, ticket);
        voices.set_here(Some(room));
        assert_eq!(
            voices.here(),
            None,
            "the join's answer and seat are ignored"
        );
        // The server lets go of it: from then on its word counts again.
        voices.set_here(None);
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, Vec::new(), None, ticket);
        assert_eq!(voices.here(), Some(room), "joined again");
    }

    #[test]
    fn a_late_leave_doesnt_undo_a_move() {
        let (me, a, b) = (UserId::new(), ChannelId::new(), ChannelId::new());
        let voices = Voices::default();
        let ticket = voices.begin_join(b);
        voices.joined_room(me, b, vec![seat(me, b, false, false)], None, ticket);
        voices.left_channel(me, a);
        assert_eq!(voices.of(me).map(|s| s.channel_id), Some(b));
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::*;

    #[test]
    fn each_unknown_person_is_looked_up_once_and_latecomers_get_a_second_round() {
        let (a, b) = (UserId::new(), UserId::new());
        let voices = Voices::default();
        assert!(voices.want_lookup(&[a]), "first: start");
        assert!(
            !voices.want_lookup(&[b]),
            "while running: queued, not started"
        );
        assert!(voices.lookup_done(), "b arrived meanwhile: go again");
        assert!(!voices.lookup_done(), "then stop");
        assert!(!voices.want_lookup(&[a, b]), "tried already: no new lookup");
        assert!(!voices.want_lookup(&[]));
    }
}
