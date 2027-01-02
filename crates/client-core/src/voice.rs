//! Voice from the client (M2a slice 1): who is in the voice channels you can see, and
//! your own seat and mute/deafen choice. Held in memory only, like presence: it is
//! ephemeral, and unknown while disconnected (a reconnect brings a fresh snapshot).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, ChannelUse, UserId};
use yapp_protocol::http::{JoinVoiceRequest, MediaGrantDto, UpdateVoiceRequest, VoiceStateDto};
use yapp_protocol::share::{ShareDto, ShareKind, ShareSlot, StartShareRequest};

use crate::call::ready;
use crate::client::{ClientEvent, ClientHandle, ConnectionState};
use crate::engine::Shared;
use crate::error::ClientError;
use crate::voice_host::HeldBack;

mod arrival;
mod fresh_start;
mod reclaim;

pub(crate) use arrival::cut_short;
pub use arrival::{MOVED_PAUSE, MovedYou};
pub(crate) use fresh_start::{give_up_seat, seat_said};
pub(crate) use reclaim::{call_stopped, ready};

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

/// Who is in voice, as heard since a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceHeard {
    /// Which snapshot: people new in another one may have been there all along.
    pub snapshot: u64,
    pub seats: Vec<VoiceStateDto>,
}

impl ClientHandle {
    /// Who is in voice in all rooms you can see; `None` while that isn't known.
    pub fn voice_heard(&self) -> Option<VoiceHeard> {
        self.shared.voice.heard()
    }

    /// Who is in `channel`'s voice room, ordered by user id; empty when unknown. For a
    /// direct or group conversation, who is in its call.
    pub fn voice_in(&self, channel: ChannelId) -> Vec<VoiceStateDto> {
        self.shared.voice.in_channel(channel)
    }

    /// Pretend these people are in voice, and nobody else, for an app's tests with an
    /// offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_voice(&self, seats: Vec<VoiceStateDto>) {
        self.shared.voice.replace(self.shared.user.id, seats);
    }

    /// Pretend the server said that `seat`'s person came, or changed, since the snapshot.
    #[cfg(feature = "testing")]
    pub fn pretend_voice_joined(&self, seat: VoiceStateDto) {
        self.shared.voice.joined(self.shared.user.id, seat);
    }

    /// Pretend the server said that `user` left `channel`.
    #[cfg(feature = "testing")]
    pub fn pretend_voice_left(&self, user: UserId, channel: ChannelId) {
        self.shared.voice.left_channel(user, channel);
    }

    /// Pretend the connection dropped, as far as who is in voice goes.
    #[cfg(feature = "testing")]
    pub fn pretend_voice_unknown(&self) {
        self.shared.voice.forget();
    }

    /// Pretend you're in `channel`'s call on this device, connected, with those in
    /// `seats` (yours among them), for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_in_voice(&self, channel: ChannelId, seats: Vec<VoiceStateDto>) {
        self.shared.set_state(ConnectionState::Online);
        let ticket = self.shared.voice.begin_join_as(channel, false);
        let me = self.shared.user.id;
        (self.shared.voice).joined_room(me, channel, seats.clone(), None, ticket);
        {
            let mut state = self.shared.voice.lock();
            (state.seat_due_on, state.gone_due_on) = (None, None);
        }
        self.shared.voice.replace(me, seats);
        self.shared
            .calls
            .set_state(crate::call::CallState::Connected);
    }

    /// Pretend you muted in the call you're in, and that it never reached the server.
    #[cfg(feature = "testing")]
    pub fn pretend_mute_not_told(&self) {
        let mine = &mut self.shared.voice.lock().mine;
        (mine.wanted.self_mute, mine.failed) = (true, true);
    }

    /// The voice channel you're in (from any of your devices), if known. While the server
    /// is away this device's call goes on, microphone included, so it's still the one.
    pub fn my_voice_channel(&self) -> Option<ChannelId> {
        (self.voice_channel_of(self.shared.user.id)).or_else(|| self.shared.voice.here_unseen())
    }

    /// The voice channel (or conversation call) `user` is in, if known.
    pub fn voice_channel_of(&self, user: UserId) -> Option<ChannelId> {
        self.shared.voice.of(user).map(|s| s.channel_id)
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

    /// Your mute or deafen here never reached the server (see
    /// [`Self::retell_voice_choice`]): others may see you unmuted, or not deafened,
    /// though this device sends nothing.
    pub fn voice_out_of_step(&self) -> bool {
        self.shared.voice.out_of_step()
    }

    /// An unmute or undeafen here never reached the server (see
    /// [`Self::retell_voice_choice`]): you're still muted, or deafened. Returns the
    /// choice that wasn't told.
    /// What this device holds of your mute and deafen and the server's word on them,
    /// for a failing test to print. Nothing secret: choices, seats and counters.
    #[doc(hidden)]
    pub fn voice_debug(&self) -> String {
        self.shared.voice.debug()
    }

    pub fn voice_louder_not_told(&self) -> Option<VoiceChoice> {
        self.shared.voice.louder_not_told()
    }

    /// Tell the server your mute and deafen as this device has them, again, after
    /// [`Self::voice_out_of_step`] or [`Self::voice_louder_not_told`].
    pub async fn retell_voice_choice(&self) -> Result<(), ClientError> {
        self.shared.voice.try_again();
        let _turn = self.shared.voice.turn().lock().await;
        tell(&self.shared).await
    }

    /// Your mute and deafen as they act on this device: a change to quieter at once, to
    /// louder once the server has it.
    pub fn voice_choice(&self) -> VoiceChoice {
        self.shared.voice.choice()
    }

    /// Join `channel`'s voice room from this device, leaving any other. Needs a gateway
    /// connection. In a direct or group conversation this joins its call, or starts it
    /// and rings everyone else there; answering a call that rings you is joining it
    /// (see [`ClientHandle::incoming_calls`]). Starting calls is rate-limited
    /// (`ClientError::RateLimited`), and one-to-one with someone blocked either way is
    /// `ClientError::Forbidden`. The join carries your mute and deafen; a change made
    /// while it's on its way follows it, and if that can't be told, it's
    /// [`Self::voice_out_of_step`] that says so, not this.
    pub async fn join_voice(&self, channel: ChannelId) -> Result<(), ClientError> {
        self.join_voice_as(channel, false).await
    }

    /// [`Self::join_voice`], with your microphone off there: the new seat starts muted
    /// and stays so until you unmute, as if you'd pressed mute on arriving. The call
    /// you're leaving isn't muted on the way, and a join that fails leaves no mute.
    pub async fn join_voice_muted(&self, channel: ChannelId) -> Result<(), ClientError> {
        self.join_voice_as(channel, true).await
    }

    async fn join_voice_as(&self, channel: ChannelId, muted: bool) -> Result<(), ClientError> {
        self.ensure_not_trying_out()?;
        self.ensure_may_use(channel, ChannelUse::Join)?;
        // A call in another client of this app ends here.
        self.shared.calls.one_call().take(&self.shared).await?;
        // Joins, leaves and telling the server your choice go one at a time, in the
        // order asked: each is for the seat the one before left.
        let _turn = self.shared.voice.turn().lock().await;
        let joined = self.join_now(channel, muted).await;
        // Changed while the join was on its way (or, if it failed, for the seat you
        // still hold): the server has the choice from before.
        if let Err(e) = tell(&self.shared).await {
            tracing::warn!(error = %e, "telling the server a mute made while joining failed");
        }
        joined
    }

    async fn join_now(&self, channel: ChannelId, muted: bool) -> Result<(), ClientError> {
        let muted = muted || self.shared.calls.one_call().comes_muted();
        // The seat can reach us from the gateway before this answer does; the call waits
        // for the pass that comes with it instead of fetching another.
        let mut joining = Joining::start(&self.shared, channel, muted);
        if !self.shared.calls.one_call().is_with(&self.shared) {
            // You've pressed Join in another client since.
            joining.ticket.refused = true;
            return Ok(());
        }
        let carried = joining.ticket.telling.sent;
        let req = JoinVoiceRequest {
            self_mute: carried.self_mute,
            self_deaf: carried.self_deaf,
        };
        // Joining again is also how you ask a call that couldn't open the microphone to
        // try again.
        self.shared.calls.want_retry();
        let asked = self.shared.calls.seat_asked();
        ready::seat_asked(&self.shared, channel);
        let joined = match self.shared.api.join_voice(channel, &req).await {
            Ok(joined) => joined,
            // The seat came all the same: you're in, and the call fetches its own pass.
            Err(e) if !e.is_refusal() && self.shared.voice.came_in(channel, &joining.ticket) => {
                tracing::info!(error = %e, "joined without the server's answer");
                return Ok(());
            }
            Err(e) => {
                joining.ticket.refused = e.is_refusal();
                return Err(e.into());
            }
        };
        ready::seat_given(&self.shared, joined.media.as_ref());
        let states = joined.states;
        learn_unknown(&self.shared, states.iter().map(|s| s.user_id));
        self.shared.voice.joined_room(
            self.shared.user.id,
            channel,
            states,
            joined.media,
            joining.ticket,
        );
        expire_echoes_later(&self.shared);
        self.voice_changed();
        (self.shared.calls).direct_with_seat(channel, joined.direct, asked);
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
    /// microphone never waits on our server. The server is told after any join still on
    /// its way. If it can't be told (an error), you're still out on this device, and a
    /// seat it goes on reporting here doesn't bring the call back; others may see you
    /// in the room until a leave gets through, so the app should offer to try again.
    pub async fn leave_voice(&self) -> Result<(), ClientError> {
        leave(&self.shared).await
    }

    /// Unmuting is refused, with the reason, while [`Self::microphone_held_back`].
    pub async fn set_self_mute(&self, self_mute: bool) -> Result<(), ClientError> {
        if !self_mute && let Some(why) = self.microphone_held_back() {
            return Err(why.refusal());
        }
        self.change_choice(|c| VoiceChoice { self_mute, ..c }).await
    }

    pub async fn set_self_deaf(&self, self_deaf: bool) -> Result<(), ClientError> {
        self.change_choice(|c| VoiceChoice { self_deaf, ..c }).await
    }

    /// Hear the call and be heard again, both in one: neither comes back alone. Refused
    /// like unmuting, with the reason, while [`Self::microphone_held_back`].
    pub async fn unmute_and_undeafen(&self) -> Result<(), ClientError> {
        if let Some(why) = self.microphone_held_back() {
            return Err(why.refusal());
        }
        self.change_choice(|_| VoiceChoice {
            self_mute: false,
            self_deaf: false,
        })
        .await
    }

    /// Hear the call again with your microphone muted, both in one, for when nobody would
    /// hear you anyway: it then takes a press of its own to be heard.
    pub async fn undeafen_muted(&self) -> Result<(), ClientError> {
        self.change_choice(|_| VoiceChoice {
            self_mute: true,
            self_deaf: false,
        })
        .await
    }

    /// Change your choice (the latest one made), and tell the server if you hold a
    /// seat. Going quieter (muting, deafening) acts on the call at once and stays even
    /// if the server can't be told ([`Self::voice_out_of_step`] says so); going louder
    /// waits until the server has it, so you never send while others are shown you
    /// muted. Louder is only ever sent by a press: one that fails, or whose connection is
    /// lost before the server took it, isn't sent later by itself
    /// ([`Self::voice_louder_not_told`]), and one the server refuses is over. Out of voice it's kept for the next join; while a join
    /// is on its way, the join tells it once there. Errors are from telling the server.
    async fn change_choice(
        &self,
        change: impl Fn(VoiceChoice) -> VoiceChoice,
    ) -> Result<(), ClientError> {
        // What opens the microphone here lifts a mute brought along from another client too.
        let muted = VoiceChoice {
            self_mute: true,
            self_deaf: false,
        };
        if !change(muted).self_mute {
            self.shared.calls.one_call().unmuted();
        }
        let tell_now = self.shared.voice.choose(self.shared.user.id, change);
        self.voice_changed();
        if !tell_now {
            return Ok(());
        }
        let _turn = self.shared.voice.turn().lock().await;
        tell(&self.shared).await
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
            .start_share(&StartShareRequest { kind, sound: false })
            .await?;
        Ok(())
    }

    /// Tell the server this device stopped sharing. Fine if it wasn't.
    pub async fn stop_sharing(&self) -> Result<(), ClientError> {
        self.shared.api.stop_share(ShareSlot::First).await?;
        Ok(())
    }

    fn voice_changed(&self) {
        voice_changed(&self.shared);
    }
}

/// See [`ClientHandle::leave_voice`].
pub(crate) async fn leave(sh: &Shared) -> Result<(), ClientError> {
    leave_here(sh);
    tell_left(sh).await
}

/// The part of leaving that's done at once, on this device.
pub(crate) fn leave_here(sh: &Shared) {
    // Not even in this same call, should you be back in it soon.
    sh.calls.take_back_camera();
    ready::leaving(sh);
    sh.voice.leave_here(sh.user.id);
    voice_changed(sh);
}

/// And the server's part, after [`leave_here`].
async fn tell_left(sh: &Shared) -> Result<(), ClientError> {
    let _turn = sh.voice.turn().lock().await;
    tell_left_now(sh).await
}

/// The same, with the voice turn held.
pub(crate) async fn tell_left_now(sh: &Shared) -> Result<(), ClientError> {
    let me = sh.user.id;
    if let Err(e) = sh.api.leave_voice().await {
        sh.voice.leave_failed();
        voice_changed(sh);
        return Err(e.into());
    }
    // A frame sent before the server took the leave may have shown us again.
    sh.voice.left(me);
    voice_changed(sh);
    Ok(())
}

pub(crate) fn voice_changed(sh: &Shared) {
    let _ = sh.events.send(ClientEvent::VoiceChanged);
    crate::declines::recheck(sh);
}

/// Tell the server your choice until it has the latest one (with the voice turn held,
/// see [`Voices::turn`]). Stops at the first change it can't tell, which
/// [`Voices::out_of_step`] then says.
async fn tell(sh: &Arc<Shared>) -> Result<(), ClientError> {
    while let Some(telling) = sh.voice.next_tell() {
        let on_its_way = OnItsWay {
            sh,
            telling,
            done: false,
        };
        let req = UpdateVoiceRequest {
            self_mute: Some(telling.sent.self_mute),
            self_deaf: Some(telling.sent.self_deaf),
        };
        let told = sh.api.update_voice(&req).await.map_err(ClientError::from);
        on_its_way.done(&told);
        told?;
    }
    Ok(())
}

/// A change on its way to the server. However the wait ends (answered, failed, or the
/// caller gave up on it), its echo is then waited for only a while.
struct OnItsWay<'a> {
    sh: &'a Arc<Shared>,
    telling: Telling,
    done: bool,
}

impl OnItsWay<'_> {
    fn done<T>(mut self, told: &Result<T, ClientError>) {
        let (voice, telling) = (&self.sh.voice, &self.telling);
        match told {
            Ok(_) => voice.answered(telling),
            // You may not: timed out, say. Trying again wouldn't help.
            Err(ClientError::Refused(_) | ClientError::Forbidden) => voice.refused(telling),
            Err(_) => voice.not_told(telling),
        }
        self.done = true;
        expire_echoes_later(self.sh);
        voice_changed(self.sh);
    }
}

impl Drop for OnItsWay<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.sh.voice.gave_up(&self.telling);
            expire_echoes_later(self.sh);
        }
    }
}

/// Tell the server a change to quieter kept while it couldn't be told (offline, or it
/// failed), now that the connection is back with the seats known: in the background,
/// after any join, leave or change before it. Fail closed means it gets there without
/// trying again by hand. One to louder is never kept.
pub(crate) fn tell_kept(sh: &Arc<Shared>) {
    if !sh.voice.to_tell() {
        return;
    }
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        let _turn = sh.voice.turn().lock().await;
        if let Err(e) = tell(&sh).await {
            tracing::debug!(error = %e, "telling the server a kept voice change failed");
        }
    });
}

/// Stop waiting for the echoes of changes sent now, once [`ECHO_WITHIN`] has passed.
fn expire_echoes_later(sh: &Arc<Shared>) {
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        tokio::time::sleep(ECHO_WITHIN).await;
        if sh.voice.expire(Instant::now()) {
            voice_changed(&sh);
        }
    });
}

/// A join waiting for the server's answer. However the wait ends (answered, failed, or
/// the caller gave up on it), the call stops waiting for its pass.
struct Joining<'a> {
    sh: &'a Arc<Shared>,
    channel: ChannelId,
    ticket: JoinTicket,
}

impl<'a> Joining<'a> {
    fn start(sh: &'a Arc<Shared>, channel: ChannelId, muted: bool) -> Self {
        let ticket = sh.voice.begin_join_as(channel, muted);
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
        if self.sh.voice.join_ended(self.channel, &self.ticket) {
            ready::no_call(self.sh);
            // Still in a room someone moved you to: you were on your way out of it.
            cut_short(self.sh);
            tell_kept(self.sh);
            // One whose word came while this join was on its way.
            give_up_seat(self.sh);
            let _ = self.sh.events.send(ClientEvent::VoiceChanged);
        }
        if self.sh.voice.here() == Some(self.channel) {
            self.sh.calls.one_call().came_in(self.sh);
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

/// Whether the microphone should send now ([`mic_open`] with this device's state), and
/// the call isn't kept quiet ([`crate::call::CallQuiet`]).
pub(crate) fn mic_open_now(sh: &Shared) -> bool {
    let here = sh.voice.here().is_some() && !sh.voice.arriving();
    let quiet = sh.calls.one_call().quiet().now().is_some();
    !quiet && mic_open(here, sh.voice.choice(), voice_input(sh), sh.voice.talking())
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
    crate::spawning::spawn(async move {
        loop {
            let asked = std::time::Instant::now();
            match sh.api.people().await {
                Ok(people) => sh.learn_people(&people, asked).await,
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

/// How long after a join without an answer the server may still give its seat: it holds one
/// for 30 s after it notices that the connection is gone.
const SEAT_MAY_COME_WITHIN: Duration = Duration::from_secs(5 * 60);

/// Which join an answer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JoinTicket {
    /// `State::here_changes` when the join began.
    here_changes: u64,
    /// The room this device was in when the join began.
    from: Option<ChannelId>,
    /// The server said no: no seat comes of it.
    refused: bool,
    /// `State::connections` when the join began.
    connection: u64,
    /// The choice it carries.
    telling: Telling,
    /// `Mine::join_words` when it began.
    join_words: u64,
    /// `State::snapshots` when it began.
    snapshots: u64,
}

#[derive(Default)]
pub(crate) struct Voices {
    inner: Mutex<State>,
    /// Held through a join, a leave, or telling the server your choice: they go one at
    /// a time, in the order asked (the lock is fair).
    turn: tokio::sync::Mutex<()>,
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
    lookup: Lookup,
    /// The pass that came with joining from this device, until used.
    pass: Option<MediaGrantDto>,
    /// A join from this device is waiting for the server's answer.
    joining: Option<ChannelId>,
    /// That join is to be muted whatever your choice was, and you haven't unmuted since.
    joining_muted: bool,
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
    /// The server said this device has a seat there all the same: to be given up
    /// ([`fresh_start::give_up_seat`]).
    unwanted: Option<ChannelId>,
    /// A pass for this seat was already asked for. The seat can reach us (from the
    /// gateway) before the join's answer does, and the call may fetch its own pass
    /// meanwhile; the join's pass is then stale, and kept it would be used for a later
    /// reconnect, after a removal may have voided it.
    pass_spent: bool,
    /// The voice channel whose seat this device holds.
    here: Option<ChannelId>,
    /// Counts this device's seats: up whenever one comes, goes or is left, so out of a room and
    /// in again is another stay. A seat kept through a lost connection, or taken back after a
    /// restart of the server, is the same.
    stay: u64,
    /// The gateway has said where that is since this client started.
    seat_told: bool,
    /// See [`Voices::beside_another`].
    beside_another: bool,
    /// Counts the gateway's `ready`s, naming the connection now up (or last up).
    connections: u64,
    /// The gateway is up, from its `ready` until it drops. Offline a change is kept,
    /// not sent (it would only fail), and told once it's back ([`tell_kept`]).
    online: bool,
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
    /// Counts the snapshots.
    snapshots: u64,
    /// Whom the gateway spoke of since the last join began: that join's answer may be older.
    spoken_of: HashSet<UserId>,
    /// The room this device is leaving: the server's words on your seat there are from
    /// before the leave, until it echoes the leave (or the leave fails).
    leaving: Option<ChannelId>,
    /// The room this device asked for: with that join on its way, or answered.
    asked: Option<ChannelId>,
    /// A join ended without an answer: the server may still give this device a seat, until
    /// then ([`fresh_start`]).
    seat_may_come: Option<Instant>,
    /// The connection on which the gateway last said where this device's seat is.
    seat_said_on: u64,
    /// The connection on which its word on the seat a join was just answered with is still
    /// to come: until it does, a word on another room is older.
    seat_due_on: Option<u64>,
    /// The connection on which its word that the seat this device left is gone is still to come:
    /// it comes before that on any seat taken since.
    gone_due_on: Option<u64>,
    /// Your choice before the gateway's word on a seat of yours while you were out here: if
    /// that turns out to be one this device doesn't want, it says nothing of your choice.
    chosen_before: Option<VoiceChoice>,
    /// Someone moved this device's seat to the room it's in, or is about to.
    arrival: Option<arrival::Arrival>,
    /// A late seat has this device in a room nobody spoke of, on its way to the one you
    /// asked for: the microphone stays closed until it's there, or stays here.
    passing: bool,
    /// Counts those moves.
    moves: u64,
    /// The server's run, as its last `ready` named it.
    run: Option<String>,
    /// The server restarted, and this device asks for its seat in this room (`here`) back:
    /// until it answers, its words on seats don't have yours ([`reclaim`]).
    reclaiming: Option<ChannelId>,
    /// When this app first heard of that run, which began no later.
    run_heard_of: Option<Instant>,
    /// Until when others may be coming back into the call after that.
    others_back_by: Option<Instant>,
    /// Why your microphone isn't let into the room it names.
    held_back: Option<(ChannelId, HeldBack)>,
    /// The connection on which the server said so last, or that nothing does.
    held_back_said_on: u64,
    /// The same as the last connection had it.
    held_back_before: Option<(ChannelId, HeldBack)>,
    /// Your own mute and deafen.
    mine: Mine,
}

/// Your own mute and deafen: what you chose, what the server says, and what's on its
/// way between them. Changes reach the server one at a time ([`Voices::turn`]).
#[derive(Debug, Default)]
struct Mine {
    /// You: whose seat is shown with this device's choice.
    me: Option<UserId>,
    /// Your latest choice: set at the press, or the server's word once nothing from this
    /// device is on its way (it was changed on another of your devices). Kept out of
    /// voice; a join carries it.
    wanted: VoiceChoice,
    /// `wanted` changed since it was last sent for your seat (or the join on its way).
    /// Once it can't be told, only if it's quieter than the server shows you.
    unsent: bool,
    /// What the server may have from this device without having answered: counted, as
    /// quieter, until it answers.
    floor: VoiceChoice,
    /// The server's word on your seat, as it came (or as it answered).
    server: Option<VoiceStateDto>,
    /// Changes sent whose echo hasn't come, oldest first. Until it comes, the server's
    /// word may be from before them: it can make you quieter here, never louder, and
    /// isn't taken as your choice.
    unechoed: VecDeque<Unechoed>,
    /// Counts the gateway's words on your seat that aren't echoes of this device's own
    /// changes: an answer is the server's word only if none came since its request. An
    /// echo is of a change sent before (echoes come in order), so it's older than any
    /// answer still to come.
    words: u64,
    /// Counts the gateway's words on your seat in the room a join is on its way to: only
    /// those are newer than its answer.
    join_words: u64,
    /// Numbers the changes sent.
    sent: u64,
    /// A change didn't reach the server, or its echo never came: see
    /// [`Voices::out_of_step`].
    failed: bool,
}

/// A change sent, waiting for its echo.
#[derive(Debug, Clone, Copy)]
struct Unechoed {
    id: u64,
    /// The seat it's for, if known.
    channel: Option<ChannelId>,
    sent: VoiceChoice,
    /// Answered (or given up on): its echo is waited for until then. A request still
    /// on its way is waited for however long it takes.
    until: Option<Instant>,
}

/// A change of your mute and deafen on its way to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Telling {
    pub(crate) sent: VoiceChoice,
    id: u64,
    /// `Mine::words` when it was sent.
    words: u64,
}

/// How long a change's echo is waited for (its request failed, or the echo was lost):
/// far longer than a gateway frame takes on a working connection.
pub(crate) const ECHO_WITHIN: Duration = Duration::from_secs(5);

/// `a` made quieter by `b`.
fn quieter(a: VoiceChoice, b: VoiceChoice) -> VoiceChoice {
    VoiceChoice {
        self_mute: a.self_mute || b.self_mute,
        self_deaf: a.self_deaf || b.self_deaf,
    }
}

/// Whether `a` is louder than `b` in any way.
fn louder(a: VoiceChoice, b: VoiceChoice) -> bool {
    b.self_mute && !a.self_mute || b.self_deaf && !a.self_deaf
}

/// The choice `seat` shows. Deafened shows as muted too, which isn't a choice to mute:
/// `keep`'s mute stays then.
fn shown_choice(seat: &VoiceStateDto, keep: VoiceChoice) -> VoiceChoice {
    VoiceChoice {
        self_mute: if seat.self_deaf {
            keep.self_mute
        } else {
            seat.self_mute
        },
        self_deaf: seat.self_deaf,
    }
}

/// Whether `seat` shows you louder than you `wanted`. With no word from the server it may
/// be showing you in any way.
fn shows_louder(seat: Option<&VoiceStateDto>, wanted: VoiceChoice) -> bool {
    let (muted, deaf) = seat.map_or((false, false), |s| (s.self_mute, s.self_deaf));
    (wanted.self_mute || wanted.self_deaf) && !muted || wanted.self_deaf && !deaf
}

/// Whether `seat` is how the server shows `sent`.
fn shows(seat: &VoiceStateDto, sent: VoiceChoice) -> bool {
    seat.self_mute == (sent.self_mute || sent.self_deaf) && seat.self_deaf == sent.self_deaf
}

impl Mine {
    /// Send `choice`, for the seat in `channel` if known. `always_echoed`: the server
    /// shows it even if nothing changes (a join); otherwise it does only if what it
    /// shows changes, so a change it already shows waits for no echo.
    fn send(
        &mut self,
        choice: VoiceChoice,
        channel: Option<ChannelId>,
        always_echoed: bool,
    ) -> Telling {
        self.sent += 1;
        self.unsent = false;
        self.floor = quieter(self.floor, choice);
        // What the server will show by the time this reaches it.
        let before = match self.unechoed.back() {
            Some(u) => Some((u.sent.self_mute || u.sent.self_deaf, u.sent.self_deaf)),
            None => self.server.map(|s| (s.self_mute, s.self_deaf)),
        };
        let shown = (choice.self_mute || choice.self_deaf, choice.self_deaf);
        if always_echoed || before != Some(shown) {
            self.unechoed.push_back(Unechoed {
                id: self.sent,
                channel,
                sent: choice,
                until: None,
            });
        }
        Telling {
            sent: choice,
            id: self.sent,
            words: self.words,
        }
    }

    /// The server answered `telling`: it has exactly that now. Its answer is also its
    /// word on your seat, unless the gateway has said something since it was sent.
    fn answered(&mut self, telling: &Telling) {
        self.floor = telling.sent;
        self.failed = false;
        self.wait_for_echo(telling, Instant::now());
        if self.words == telling.words
            && let Some(seat) = &mut self.server
        {
            seat.self_mute = telling.sent.self_mute || telling.sent.self_deaf;
            seat.self_deaf = telling.sent.self_deaf;
        }
    }

    /// `telling` was answered (or given up on) at `now`: its echo is waited for a while
    /// more.
    fn wait_for_echo(&mut self, telling: &Telling, now: Instant) {
        if let Some(u) = self.unechoed.iter_mut().find(|u| u.id == telling.id) {
            u.until = Some(now + ECHO_WITHIN);
        }
    }

    /// Nothing is waited for any more, nor left to send, and `seat` is the server's last
    /// word. Where it agrees with you, it counts again. Where it doesn't, the change
    /// wasn't told: a quieter one (a mute) is still to tell, never given up to an
    /// older louder word, and a louder one (an unmute) leaves you as quiet as the
    /// server says. Either way it's said ([`Voices::out_of_step`],
    /// [`Voices::louder_not_told`]).
    fn waited_out(&mut self, seat: &VoiceStateDto) {
        if shows(seat, self.wanted) {
            self.floor = VoiceChoice::default();
            self.failed = false;
            return;
        }
        self.unsent |= shows_louder(Some(seat), self.wanted);
        self.failed = true;
    }

    /// `wanted` can't be told now. What's quieter than the server shows you, or than a
    /// change that may have reached it, goes once it can be; what's louder doesn't: a
    /// microphone opens when you press, not when a connection comes back.
    fn keep_if_quieter(&mut self) {
        let wanted = self.wanted;
        self.unsent = shows_louder(self.server.as_ref(), wanted)
            || self.unechoed.iter().any(|u| louder(u.sent, wanted));
    }

    /// What failed to make you louder is over: from here on you want what you are.
    fn give_up_louder(&mut self) {
        if self.failed {
            self.wanted = self.choice(true);
        }
    }

    /// The gateway's word on your seat (`None`: you have none). A join on its way to
    /// `joining` keeps what's for it, as does a seat this device holds, passed as
    /// `joining` when the word doesn't confirm it gone ([`Voices::replace`]).
    fn heard(&mut self, seat: Option<VoiceStateDto>, joining: Option<ChannelId>) {
        let Some(seat) = seat else {
            self.words += 1;
            self.give_up_louder();
            self.server = None;
            if joining.is_some() {
                // What's still to tell stays, and so does saying it wasn't told.
                self.unechoed.retain(|u| u.channel == joining);
            } else {
                self.unechoed.clear();
                self.floor = VoiceChoice::default();
                self.unsent = false;
                self.failed = false;
            }
            return;
        };
        self.server = Some(seat);
        if joining == Some(seat.channel_id) {
            self.join_words += 1;
        }
        // It got there after all.
        if self.failed && self.unsent && shows(&seat, self.wanted) {
            self.failed = false;
            self.unsent = false;
        }
        // Echoes come in the order sent: only the oldest can be next.
        let echo = self.unechoed.front().is_some_and(|u| {
            u.channel.is_none_or(|c| c == seat.channel_id) && shows(&seat, u.sent)
        });
        if echo {
            self.unechoed.pop_front();
        } else {
            self.words += 1;
        }
        if self.unechoed.is_empty() && !self.unsent {
            // Nothing from here is on its way: this is your choice, made anywhere.
            self.wanted = shown_choice(&seat, self.wanted);
            self.floor = VoiceChoice::default();
            self.failed = false;
        }
    }

    /// Your choice as it acts: `wanted`, made quieter by what the server may have while
    /// you may hold a seat (`seated`).
    fn choice(&self, seated: bool) -> VoiceChoice {
        if !seated {
            return self.wanted;
        }
        let mut choice = quieter(self.wanted, self.floor);
        if let Some(seat) = &self.server {
            let says = VoiceChoice {
                self_mute: seat.self_mute && !seat.self_deaf,
                self_deaf: seat.self_deaf,
            };
            choice = quieter(choice, says);
        }
        choice
    }

    /// Out of voice: nothing is on its way, or still to tell. Your choice stays.
    fn reset(&mut self) {
        self.give_up_louder();
        self.server = None;
        self.unechoed.clear();
        self.floor = VoiceChoice::default();
        self.unsent = false;
        self.failed = false;
    }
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

    /// The room this device's seat is in, and whether anyone but you (`me`) has a seat
    /// there: `None` for that while seats aren't known, others may be on their way back
    /// after a restart of the server, or you're on your way elsewhere.
    pub(crate) fn company(&self, me: UserId) -> (Option<ChannelId>, Option<bool>) {
        let state = self.lock();
        let Some(room) = state.here else {
            return (None, None);
        };
        let known = state.seats_known && state.joining.is_none();
        let anyone = || (state.seats.values()).any(|s| s.channel_id == room && s.user_id != me);
        let more_may_come = state.others_coming_back(Instant::now());
        let company = known.then(anyone).filter(|any| *any || !more_may_come);
        (Some(room), company)
    }

    /// Where this device's seat is while the server's word on seats is missing.
    fn here_unseen(&self) -> Option<ChannelId> {
        let state = self.lock();
        state.here.filter(|_| !state.seats_known())
    }

    /// Where this device's seat is; a pass for anywhere else is no use any more, and a
    /// push-to-talk key held for another seat is let go.
    pub(crate) fn set_here(&self, here: Option<ChannelId>) {
        let mut state = self.lock();
        let snapshot = std::mem::take(&mut state.snapshot_due);
        if snapshot && std::mem::take(&mut state.joined_before_snapshot) {
            return;
        }
        let gone_was_due = state.gone_due_on == Some(state.connections);
        if here.is_none() {
            state.gone_due_on = None;
        }
        // Of before the join: that seat's own word comes first. That you have none is of before
        // only if you left one and that was still to be said; else it was taken from you.
        let due = state.seat_due_on == Some(state.connections);
        if due && here != state.here && (here.is_some() || gone_was_due) {
            return;
        }
        state.seat_due_on = None;
        state.unwanted = here.filter(|_| here == state.left);
        if state.unwanted.is_some() {
            return;
        }
        // The restarted server has no seat for you, which is why it's being asked. With one
        // on another of your devices (it's in the snapshot before this), it has: that's
        // where you are now.
        let forgot = snapshot && here.is_none() && state.mine.server.is_none();
        if forgot && state.reclaiming.is_some() {
            return;
        }
        state.reclaiming = None;
        // A seat asked back may still be given to this device after it was done there.
        if !forgot {
            state.left = None;
        }
        state.leaving = None;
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
            state.seat_goes(here);
        } else if state.joining.is_none() {
            state.stays();
        }
        // The server says this device holds no seat: nothing for one is awaited, or
        // still to tell (your choice stays, for the next join).
        if state.here.is_some() && here.is_none() && state.joining.is_none() {
            state.mine.reset();
        }
        // The seat you have all the same is your other device's: it's heard, and can be
        // muted from here.
        if here.is_none() && state.mine.server.is_none() {
            let joining = state.joining;
            let seat = state.mine.me.and_then(|me| state.seats.get(&me).copied());
            if seat.is_some() {
                state.mine.heard(seat, joining);
            }
        }
        state.here = here;
        // What holds you back is said before the seats. They came with yours, so what was
        // only kept from before a restart is over: the server won't say that nothing does.
        if snapshot && here.is_some() && state.held_back_said_on != state.connections {
            state.held_back = None;
        }
        state.mute_if_held_back();
        let room = here.map(|c| c.to_string());
        if state
            .pass
            .as_ref()
            .is_some_and(|p| Some(&p.room) != room.as_ref())
        {
            state.pass = None;
        }
    }

    /// The server has this device in a room it isn't in, as it says on this connection (your
    /// other device may have that seat since the last one), and you haven't joined since.
    fn seat_unwanted(&self) -> bool {
        let state = self.lock();
        let out = state.here.is_none() && state.joining.is_none();
        let said = state.online && state.seat_said_on == state.connections;
        out && said && state.unwanted.is_some() && state.unwanted == state.left
    }

    /// The server let go of that seat.
    fn given_back(&self, user: UserId) {
        self.lock().unwanted = None;
        self.left(user);
    }

    /// What you may send in `room` changed: your microphone isn't let in, for `why`, or
    /// (`None`) it is, which unmutes nothing.
    pub(crate) fn set_held_back(&self, room: ChannelId, why: Option<HeldBack>) {
        let mut state = self.lock();
        state.held_back = why.map(|why| (room, why));
        state.held_back_said_on = state.connections;
        state.mute_if_held_back();
    }

    /// Why your microphone isn't let into the room this device is in.
    pub(crate) fn held_back(&self) -> Option<HeldBack> {
        self.lock().held_back_here()
    }

    pub(crate) fn joining(&self) -> Option<ChannelId> {
        self.lock().joining
    }

    /// The gateway said `ready`: its seat snapshot is next.
    pub(crate) fn connected(&self) {
        let mut state = self.lock();
        state.connections += 1;
        // Said again if it still holds, before the seats come. A connection that dropped
        // before they did said nothing: what the one before it said stands.
        if state.held_back.is_some() || !state.snapshot_due {
            state.held_back_before = state.held_back.take();
        }
        // A louder press from before the connection dropped is over, though the server may
        // have taken it: it's told what you are.
        let choice = state.choice();
        if louder(state.mine.wanted, choice) {
            state.mine.wanted = choice;
            state.mine.unsent = true;
        }
        state.online = true;
        state.snapshot_due = true;
        state.joined_before_snapshot = false;
    }

    /// A join of `channel` from this device starts, carrying your choice now; hand its
    /// answer the ticket.
    #[cfg(test)]
    pub(crate) fn begin_join(&self, channel: ChannelId) -> JoinTicket {
        self.begin_join_as(channel, false)
    }

    /// A join of `channel`, `muted` there whatever your choice: the new seat starts
    /// muted, and the seat you're leaving is left as it is (not quieter meanwhile, here
    /// or on the server). Answered, the server's word on the new seat makes muted your
    /// choice, as pressing mute there would; failed, nothing of it stays.
    pub(crate) fn begin_join_as(&self, channel: ChannelId, muted: bool) -> JoinTicket {
        self.lock().begin_join(channel, muted)
    }

    /// The join of `channel` (`ticket`) failed or was given up on: nothing of it is
    /// awaited any more. Returns whether it was still on its way (answered, or left,
    /// it isn't).
    pub(crate) fn join_ended(&self, channel: ChannelId, ticket: &JoinTicket) -> bool {
        let mut state = self.lock();
        if state.joining != Some(channel) {
            return false;
        }
        state.joining = None;
        let id = ticket.telling.id;
        state.mine.unechoed.retain(|u| u.id != id);
        state.asked = state.here;
        state.stays();
        if !ticket.refused {
            state.seat_may_come();
        }
        if state.here == Some(channel) && ticket.from != Some(channel) {
            // Joined muted, that's your choice from here on, as with an answer.
            state.mine.wanted.self_mute |= std::mem::take(&mut state.joining_muted);
        }
        true
    }

    /// The join of `channel` (`ticket`), still on its way, brought this device there: the
    /// gateway said so before any answer.
    fn came_in(&self, channel: ChannelId, ticket: &JoinTicket) -> bool {
        let state = self.lock();
        let there = Some(channel);
        state.joining == there && state.here == there && ticket.from != there
    }

    /// You left voice: out at once on this device, whatever the server says until it
    /// lets go of the seat (see `State::left`).
    pub(crate) fn leave_here(&self, me: UserId) {
        let mut state = self.lock();
        // Leaving again, as when it failed, is leaving the same room.
        state.left = state.here.or(state.joining).or(state.left);
        state.leaving = state.left;
        let has_seat = state.here.is_some() && state.seats_known();
        if has_seat && state.online && !state.snapshot_due {
            state.gone_due_on = Some(state.connections);
        }
        if state.joining.is_some() {
            state.seat_may_come();
        }
        state.out();
        state.seats.remove(&me);
    }

    /// The join's pass, if still unused; from now on this seat's passes come from the
    /// server.
    pub(crate) fn take_pass(&self) -> Option<MediaGrantDto> {
        let mut state = self.lock();
        state.pass_spent = true;
        state.pass.take()
    }

    fn heard(&self) -> Option<VoiceHeard> {
        let state = self.lock();
        state.seats_known.then(|| VoiceHeard {
            snapshot: state.snapshots,
            seats: state.seats.values().map(|s| state.shown(*s)).collect(),
        })
    }

    pub(crate) fn in_channel(&self, channel: ChannelId) -> Vec<VoiceStateDto> {
        let state = self.lock();
        let mut states: Vec<_> = (state.seats.values())
            .filter(|s| s.channel_id == channel)
            .map(|s| state.shown(*s))
            .collect();
        states.sort_by_key(|s| s.user_id);
        states
    }

    pub(crate) fn of(&self, user: UserId) -> Option<VoiceStateDto> {
        let state = self.lock();
        state.seats.get(&user).map(|s| state.shown(*s))
    }

    /// The share in `slot` the server shows of `me`, on this device's seat.
    pub(crate) fn my_share_here(&self, me: UserId, slot: ShareSlot) -> Option<ShareDto> {
        self.here()?;
        self.of(me)?.share(slot)
    }

    pub(crate) fn choice(&self) -> VoiceChoice {
        self.lock().choice()
    }

    /// `user` isn't in `room`, for all the server said of seats; false while it said nothing.
    pub(crate) fn elsewhere(&self, user: UserId, room: ChannelId) -> bool {
        let state = self.lock();
        state.seats_known && state.seats.get(&user).is_none_or(|s| s.channel_id != room)
    }

    /// A fresh snapshot replaces everything we knew. Your own seat in it (taken on any
    /// device) also sets your choice, so this device's buttons match. A snapshot older
    /// than a join from this device says nothing of your seat: the join's own seat word,
    /// and every change after it, follow it. One without your seat while this device holds
    /// one doesn't discard what's on its way or still to tell: the seat word that follows
    /// says whether the seat is gone ([`Self::set_here`]).
    pub(crate) fn replace(&self, me: UserId, states: Vec<VoiceStateDto>) {
        let mut state = self.lock();
        let held = state.seats.get(&me).copied();
        state.seats = states.into_iter().map(|s| (s.user_id, s)).collect();
        state.seats_known = true;
        state.snapshots += 1;
        let joined_since_ready = state.joining.is_some() && state.joining_on == state.connections;
        if state.snapshot_due && (state.joined_before_snapshot || joined_since_ready) {
            state.mine.me = Some(me);
            match held {
                Some(seat) => state.seats.insert(me, seat),
                None => state.seats.remove(&me),
            };
            return;
        }
        let mine = state.seats.get(&me).copied();
        if mine.is_none() && state.here.is_some() {
            state.mine.me = Some(me);
            let held = state.joining.or(state.here);
            state.mine.heard(None, held);
            return;
        }
        state.hear(me, mine);
    }

    /// Someone joined or changed: replaces what we held for them.
    pub(crate) fn joined(&self, me: UserId, seat: VoiceStateDto) {
        let mut state = self.lock();
        state.spoken_of.insert(seat.user_id);
        state.seats.insert(seat.user_id, seat);
        if seat.user_id == me {
            state.hear(me, Some(seat));
        }
    }

    /// `user` left `channel` (a later join elsewhere may already be held: keep that).
    pub(crate) fn left_channel(&self, user: UserId, channel: ChannelId) {
        let mut state = self.lock();
        // The echo of this device's leave.
        if Some(user) == state.mine.me && state.leaving == Some(channel) {
            state.leaving = None;
        }
        state.spoken_of.insert(user);
        if state
            .seats
            .get(&user)
            .is_some_and(|s| s.channel_id == channel)
        {
            state.seats.remove(&user);
            state.heard_gone(user);
        }
    }

    /// We joined `channel` from this device: `states` is everyone there now, and `pass`
    /// came with it. The seat is ours here unless the gateway has said otherwise since
    /// the join began (`ticket`): its word is the later one. The pass is kept for the
    /// call unless the call already asked for one for this seat.
    pub(crate) fn left(&self, user: UserId) {
        let mut state = self.lock();
        state.seats.remove(&user);
        state.heard_gone(user);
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
        state.mine.me = Some(me);
        state.joining = None;
        // Left meanwhile, or moved on: the ticket is stale and this changes nothing.
        let fresh = state.here_changes == ticket.here_changes;
        if fresh {
            // Back in the room being left: the word on the new seat may have come already,
            // taken for one on the old. Not if the one on the old being gone is to come first.
            let gone_due = state.gone_due_on == Some(state.connections);
            let word_may_be_in = state.left == Some(channel) && !gone_due;
            state.left = None;
            state.unwanted = None;
            state.leaving = None;
            state.reclaiming = None;
            if state.here != Some(channel) {
                state.talking = false;
                state.pass_spent = false;
                state.seat_goes(Some(channel));
                state.seat_due_on = (!word_may_be_in).then_some(ticket.connection);
            }
            state.here = Some(channel);
            state.mute_if_held_back();
            state.here_changes += 1;
            state.joined_before_snapshot =
                state.snapshot_due && ticket.connection == state.connections;
        }
        state.pass = if state.here == Some(channel) && !state.pass_spent {
            pass
        } else {
            None
        };
        // The gateway said where your seat is since the join began: the answer's word on
        // it is older. So it may be of anyone else the gateway spoke of since, and of everyone
        // if new seats came: what changed after the answer follows over the gateway.
        let mine_newer = state.mine.join_words != ticket.join_words;
        let all_newer = state.snapshots != ticket.snapshots;
        let spoken_of = std::mem::take(&mut state.spoken_of);
        let newer = |user: UserId| match user == me {
            true => mine_newer,
            false => all_newer || spoken_of.contains(&user),
        };
        (state.seats).retain(|user, s| newer(*user) || (*user != me && s.channel_id != channel));
        let answered = states.into_iter().filter(|s| !newer(s.user_id));
        state.seats.extend(answered.map(|s| (s.user_id, s)));
        // The server took the join's choice. Its answer is its word on your seat too,
        // unless the gateway has said something since the join began.
        let seat = state.seats.get(&me).copied();
        // Joined muted, that's your choice from here on. Deafened, no word of the server's
        // shows it.
        let muted = std::mem::take(&mut state.joining_muted) && state.here.is_some();
        let mine = &mut state.mine;
        mine.wanted.self_mute |= muted;
        mine.wait_for_echo(&ticket.telling, Instant::now());
        // Stale (left meanwhile, or moved on): it says nothing of your seat now.
        if fresh {
            mine.floor = ticket.telling.sent;
            // Something louder pressed since, and lost with the connection, still is.
            mine.failed = !mine.unsent && louder(mine.wanted, ticket.telling.sent);
            if !mine_newer {
                mine.server = seat;
            }
        }
    }

    /// You chose `change` of your latest choice. Returns whether to tell the server now:
    /// not out of voice (the next join carries it), nor while a join is on its way
    /// (that join tells it once there), nor while disconnected ([`Mine::keep_if_quieter`]).
    pub(crate) fn choose(&self, me: UserId, change: impl Fn(VoiceChoice) -> VoiceChoice) -> bool {
        let mut state = self.lock();
        state.mine.me = Some(me);
        state.mine.give_up_louder();
        let wanted = state.mine.wanted;
        state.mine.wanted = change(wanted);
        state.chosen_before = None;
        // Deafening leaves a join on its way as muted as it was asked to be.
        let there = change(VoiceChoice {
            self_mute: true,
            ..wanted
        });
        state.joining_muted &= there.self_mute;
        state.mute_if_held_back();
        let joining = state.joining.is_some();
        let seated = state.seated();
        state.mine.unsent = seated || joining;
        if !state.online {
            state.mine.failed = false;
            state.connection_gone();
        }
        seated && !joining && state.online && state.reclaiming.is_none()
    }

    /// You pressed Try again: your choice is to tell even if it was sent already. A press
    /// like any other, so disconnected it's nothing to keep.
    pub(crate) fn try_again(&self) {
        let mut state = self.lock();
        state.mine.unsent |= state.online && state.seated();
    }

    /// Your choice to send now, if the server doesn't have it yet and you hold a seat.
    /// Call with the turn held ([`Self::turn`]), and report the answer.
    pub(crate) fn next_tell(&self) -> Option<Telling> {
        let mut state = self.lock();
        if !state.seated() {
            state.mine.unsent = false;
            return None;
        }
        // Kept for when the connection is back, and the seat.
        if !state.online || !state.mine.unsent || state.reclaiming.is_some() {
            return None;
        }
        let channel = (state.mine.server.map(|s| s.channel_id)).or(state.here);
        let wanted = state.mine.wanted;
        Some(state.mine.send(wanted, channel, false))
    }

    /// Whether a change is still to tell and can be now: connected, holding a seat, no
    /// join on its way (which tells it itself). After a reconnect, call [`tell_kept`].
    pub(crate) fn to_tell(&self) -> bool {
        let state = self.lock();
        let on_its_way = state.joining.is_some() || state.reclaiming.is_some();
        state.online && state.mine.unsent && state.seated() && !on_its_way
    }

    /// The server took `telling`. Louder, it opens nothing if the connection was lost
    /// meanwhile, as one that wasn't sent yet.
    pub(crate) fn answered(&self, telling: &Telling) {
        let mut state = self.lock();
        let before = state.choice();
        let online = state.online;
        let mine = &mut state.mine;
        mine.answered(telling);
        if !online {
            mine.floor = quieter(mine.floor, before);
            mine.failed = !mine.unsent && louder(mine.wanted, mine.floor);
        }
    }

    /// `telling` didn't reach the server (or may not have). Quieter, it's still to tell,
    /// and others may see you louder than you are ([`Self::out_of_step`]); louder, you
    /// stay as you were, and it's yours to try again ([`Self::louder_not_told`]).
    pub(crate) fn not_told(&self, telling: &Telling) {
        let mut state = self.lock();
        let mine = &mut state.mine;
        mine.keep_if_quieter();
        mine.unechoed.retain(|u| u.id != telling.id);
        mine.failed = true;
    }

    /// The server won't have `telling`: your choice is what it shows again, or what you
    /// chose since if that's quieter. Nothing louder is left to send or to try again.
    pub(crate) fn refused(&self, telling: &Telling) {
        let mut state = self.lock();
        let mine = &mut state.mine;
        mine.unechoed.retain(|u| u.id != telling.id);
        mine.wanted = mine.choice(true);
        // No word of what it shows: muted, then.
        mine.wanted.self_mute |= mine.server.is_none();
        mine.keep_if_quieter();
        mine.failed = mine.unsent;
    }

    /// Changes whose echo didn't come within [`ECHO_WITHIN`] of their answer aren't
    /// waited for any more (one still on its way always is): the server's next word is your choice again. That opens nothing by
    /// itself (a mute fails closed: it stays even if the server never had it), but
    /// [`Self::out_of_step`] then says if others may see you louder. Returns whether
    /// any ended.
    pub(crate) fn expire(&self, now: Instant) -> bool {
        let mut state = self.lock();
        let mine = &mut state.mine;
        let waited = mine.unechoed.len();
        mine.unechoed
            .retain(|u| u.until.is_none_or(|until| until > now));
        let ended = mine.unechoed.len() != waited;
        if ended
            && mine.unechoed.is_empty()
            && !mine.unsent
            && let Some(seat) = mine.server
        {
            mine.waited_out(&seat);
        }
        ended
    }

    /// You're quieter here than the server shows you, as a change didn't reach it (or
    /// its echo never came). Others may see you unmuted, or not deafened, though
    /// nothing is sent.
    pub(crate) fn out_of_step(&self) -> bool {
        let state = self.lock();
        let Some(seat) = state.mine.server else {
            return false;
        };
        let choice = state.choice();
        state.mine.failed
            && ((choice.self_mute || choice.self_deaf) && !seat.self_mute
                || choice.self_deaf && !seat.self_deaf)
    }

    /// A louder change (unmuting, undeafening) that didn't reach the server: you're
    /// still quieter than you chose. Returns the choice not told.
    pub(crate) fn louder_not_told(&self) -> Option<VoiceChoice> {
        let state = self.lock();
        let wanted = state.mine.wanted;
        (state.mine.failed && louder(wanted, state.choice())).then_some(wanted)
    }

    /// A change on its way when its future was dropped: its echo is waited for a while,
    /// as if answered, but nothing about what the server has is assumed.
    pub(crate) fn gave_up(&self, telling: &Telling) {
        self.lock().mine.wait_for_echo(telling, Instant::now());
    }

    /// The leave didn't reach the server: the seat it reports is yours again to hear of
    /// (this device stays out of the call, see `State::left`).
    pub(crate) fn leave_failed(&self) {
        let mut state = self.lock();
        state.leaving = None;
        state.gone_due_on = None;
    }

    pub(crate) fn debug(&self) -> String {
        let state = self.lock();
        format!(
            "choice {:?} here {:?} joining {:?} leaving {:?} {:?}",
            state.choice(),
            state.here,
            state.joining,
            state.leaving,
            state.mine
        )
    }

    /// Held through each join, leave, and telling of your choice
    /// ([`ClientHandle::join_voice`]).
    pub(crate) fn turn(&self) -> &tokio::sync::Mutex<()> {
        &self.turn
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

    /// Whether the seats held are the server's word, yours among them: a snapshot came
    /// since the connection last dropped, from a server that knows where you are.
    pub(crate) fn seats_known(&self) -> bool {
        self.lock().seats_known()
    }

    /// Which of this device's seats it has now, or since when it has none ([`State::stay`]).
    pub(crate) fn stay(&self) -> u64 {
        self.lock().stay
    }

    /// Where this device's seat is, and which one that is.
    pub(crate) fn here_now(&self) -> (Option<ChannelId>, u64) {
        let state = self.lock();
        (state.here, state.stay)
    }

    /// The stay that the gateway speaks of now; `None` while a join was answered and its word on
    /// that seat is still to come: what it says until then is of before.
    pub(crate) fn stay_spoken_of(&self) -> Option<u64> {
        let state = self.lock();
        if state.seat_due_on == Some(state.connections) {
            return None;
        }
        // Back in the room you left, its word on the seat came before the join's answer, which
        // begins the stay.
        let begins = state.unwanted.is_some() && state.unwanted == state.joining;
        Some(state.stay + u64::from(begins))
    }

    /// The run of the server that was last heard from, if it names one.
    pub(crate) fn run(&self) -> Option<String> {
        self.lock().run.clone()
    }

    /// Which connection is up, or was last.
    fn connection(&self) -> u64 {
        self.lock().connections
    }

    pub(crate) fn forget(&self) -> bool {
        let mut state = self.lock();
        // A new connection may bring people we couldn't find before.
        state.lookup.tried.clear();
        let had = !state.seats.is_empty();
        state.seats.clear();
        state.seats_known = false;
        state.online = false;
        // Your seat with them: until the next snapshot, a change is kept, not sent, and
        // you stay as quiet as you were.
        if state.seated() {
            state.mine.floor = state.choice();
        }
        state.mine.server = None;
        state.connection_gone();
        had
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl State {
    /// You may hold a seat: the server or the gateway says so (on any device).
    fn seated(&self) -> bool {
        self.here.is_some() || self.mine.server.is_some()
    }

    /// See [`Voices::seats_known`].
    fn seats_known(&self) -> bool {
        self.seats_known && self.reclaiming.is_none()
    }

    /// See [`Voices::begin_join_as`].
    fn begin_join(&mut self, channel: ChannelId, muted: bool) -> JoinTicket {
        if !self.seated() {
            self.mine.floor = VoiceChoice::default();
        }
        self.joining = Some(channel);
        self.chosen_before = None;
        self.joining_muted = muted;
        self.asked = Some(channel);
        self.joining_on = self.connections;
        self.spoken_of.clear();
        self.mine.give_up_louder();
        let wanted = self.mine.wanted;
        let carried = VoiceChoice {
            self_mute: wanted.self_mute || muted,
            ..wanted
        };
        let floor = self.mine.floor;
        let telling = self.mine.send(carried, Some(channel), true);
        if carried != wanted {
            // The mute is the new seat's: the answer sets it there (`joined_room`).
            self.mine.floor = floor;
        }
        JoinTicket {
            here_changes: self.here_changes,
            from: self.here,
            refused: false,
            connection: self.connections,
            telling,
            join_words: self.mine.join_words,
            snapshots: self.snapshots,
        }
    }

    /// This device is out of voice, whatever was on its way.
    fn out(&mut self) {
        self.reclaiming = None;
        self.joining = None;
        self.asked = None;
        self.seat_goes(None);
        self.here = None;
        self.here_changes += 1;
        self.pass = None;
        self.talking = false;
        self.mine.reset();
    }

    fn seat_may_come(&mut self) {
        self.seat_may_come = Some(Instant::now() + SEAT_MAY_COME_WITHIN);
    }

    fn choice(&self) -> VoiceChoice {
        self.mine.choice(self.seated() || self.joining.is_some())
    }

    /// Why your microphone isn't let into the room this device is in.
    fn held_back_here(&self) -> Option<HeldBack> {
        let (room, why) = self.held_back?;
        (self.here == Some(room)).then_some(why)
    }

    /// While your microphone isn't let in, muted is what the server shows whatever it's
    /// told, so it's also what you want: undeafening is then only that, and once you may
    /// speak again, it takes a press.
    fn mute_if_held_back(&mut self) {
        if self.held_back_here().is_some() {
            self.mine.wanted.self_mute = true;
        }
    }

    /// Disconnected: what's still to tell is kept if it's quieter. Something louder is
    /// over, which is said ([`Voices::louder_not_told`]): it takes another press.
    fn connection_gone(&mut self) {
        if self.mine.unsent {
            self.mine.keep_if_quieter();
            self.mine.failed |= louder(self.mine.wanted, self.choice());
        }
    }

    /// The gateway's word on your seat. On the room this device is leaving, it's from
    /// before the leave.
    fn hear(&mut self, me: UserId, seat: Option<VoiceStateDto>) {
        self.mine.me = Some(me);
        if seat.is_some_and(|s| Some(s.channel_id) == self.leaving) {
            return;
        }
        if seat.is_some() && self.here.is_none() && self.joining.is_none() {
            self.chosen_before.get_or_insert(self.mine.wanted);
        }
        let joining = self.joining;
        self.mine.heard(seat, joining);
    }

    /// `user`'s seat is gone: if it was yours, the gateway said so.
    fn heard_gone(&mut self, user: UserId) {
        if Some(user) == self.mine.me {
            let joining = self.joining;
            self.mine.heard(None, joining);
        }
    }

    /// `seat` as shown here: yours with this device's choice (it may be ahead of the
    /// server's word, or holding against an older one).
    fn shown(&self, seat: VoiceStateDto) -> VoiceStateDto {
        if Some(seat.user_id) != self.mine.me {
            return seat;
        }
        let choice = self.choice();
        VoiceStateDto {
            self_mute: choice.self_mute || choice.self_deaf,
            self_deaf: choice.self_deaf,
            ..seat
        }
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
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        }
    }

    const MUTED: VoiceChoice = VoiceChoice {
        self_mute: true,
        self_deaf: false,
    };
    const DEAF: VoiceChoice = VoiceChoice {
        self_mute: true,
        self_deaf: true,
    };
    const OPEN: VoiceChoice = VoiceChoice {
        self_mute: false,
        self_deaf: false,
    };

    #[test]
    fn your_seat_from_another_device_sets_the_choice_here() {
        let (me, other, room) = (UserId::new(), UserId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.connected();
        voices.joined(me, seat(other, room, true, false));
        assert_eq!(voices.choice(), OPEN, "others' seats don't");

        voices.joined(me, seat(me, room, true, false));
        assert_eq!(voices.choice(), MUTED);
        // Unmuted here, not told yet; deafened shows as muted, which isn't a choice to
        // mute.
        assert!(voices.choose(me, |_| OPEN), "a seat to tell");
        voices.replace(me, vec![seat(me, room, true, true)]);
        let deaf_only = VoiceChoice {
            self_mute: false,
            self_deaf: true,
        };
        assert_eq!(voices.choice(), deaf_only);
    }

    /// You, in a room on this device, unmuted as far as the server knows: connected,
    /// with the connection's snapshot and seat word in.
    fn seated() -> (Voices, UserId, ChannelId) {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.connected();
        voices.replace(me, vec![seat(me, room, false, false)]);
        voices.set_here(Some(room));
        (voices, me, room)
    }

    /// A change made while disconnected is kept, and acts at once if quieter, but
    /// isn't sent (it would only fail); once connected again, with the seats known,
    /// it's to tell, and a snapshot from before it doesn't undo it.
    #[test]
    fn a_change_made_offline_is_kept_and_told_once_back() {
        let (voices, me, room) = seated();
        voices.forget();
        assert!(!voices.choose(me, |_| MUTED), "not sent while offline");
        assert_eq!(voices.choice(), MUTED, "acts at once");
        assert!(!voices.to_tell());
        voices.connected();
        voices.replace(me, vec![seat(me, room, false, false)]);
        voices.set_here(Some(room));
        assert_eq!(voices.choice(), MUTED, "the snapshot is from before it");
        assert!(voices.to_tell(), "told once back");
        assert_eq!(voices.next_tell().map(|t| t.sent), Some(MUTED));
    }

    /// A change that couldn't be told stays said ("others may hear you") through a word
    /// that you have no seat, while this device still holds one.
    #[test]
    fn a_change_not_told_stays_said_through_a_word_without_your_seat() {
        let (voices, me, _room) = seated();
        let muting = tell(&voices, me, MUTED);
        voices.not_told(&muting);
        assert!(voices.out_of_step());
        voices.forget();
        voices.connected();
        voices.replace(me, Vec::new());
        assert!(voices.lock().mine.failed, "still not told");
        assert!(voices.to_tell());
    }

    /// `voices`' choice now `choice`, sent: returns what's on its way.
    fn tell(voices: &Voices, me: UserId, choice: VoiceChoice) -> Telling {
        assert!(voices.choose(me, |_| choice));
        voices.next_tell().expect("something to tell")
    }

    /// Try again, pressed.
    fn again(voices: &Voices) -> Option<Telling> {
        voices.try_again();
        voices.next_tell()
    }

    /// Muting right after joining: the join's own seat word (unmuted) can arrive after
    /// the mute's answer. Until the gateway echoes the mute, it can't unmute you, and the
    /// server's word is kept as it came (you're only shown muted).
    #[test]
    fn a_join_seat_landing_after_the_answer_doesnt_unmute() {
        let (voices, me, room) = seated();
        let muting = tell(&voices, me, MUTED);
        voices.answered(&muting);
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED, "not unmuted by the older word");
        assert!(voices.of(me).unwrap().self_mute, "shown muted");
        assert!(voices.in_channel(room)[0].self_mute);
        assert!(
            !voices.lock().seats[&me].self_mute,
            "the server's word is kept as it came"
        );
        voices.replace(me, vec![seat(me, room, false, false)]);
        assert_eq!(voices.choice(), MUTED, "nor by a snapshot");

        voices.joined(me, seat(me, room, true, false));
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN, "echoed: unmuted on another device");
    }

    /// While a change is on its way, the server's word counts only toward quieter, and
    /// only what you chose is added to it: an unmute here, once answered, counts, and
    /// the server's later words are yours again (never stuck muted).
    #[test]
    fn what_was_sent_holds_until_echoed_and_an_answered_unmute_counts() {
        let (voices, me, room) = seated();
        let muting = tell(&voices, me, MUTED);
        voices.joined(me, seat(me, room, true, true));
        assert_eq!(voices.choice(), DEAF, "deafened elsewhere: quieter counts");
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(
            voices.choice(),
            MUTED,
            "undeafened elsewhere: the mute on its way stays"
        );
        voices.answered(&muting);

        let unmuting = tell(&voices, me, OPEN);
        assert_eq!(voices.choice(), MUTED, "louder waits for the answer");
        voices.answered(&unmuting);
        assert_eq!(voices.choice(), OPEN);
        voices.joined(me, seat(me, room, true, false));
        assert_eq!(
            voices.choice(),
            MUTED,
            "the mute's echo, late: quieter is safe"
        );
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN, "the unmute's echo: not stuck muted");
    }

    /// Mute, unmute, mute, all sent before any echo: the first two echoes don't make
    /// the last change look echoed. Each echo ends only the oldest change waiting.
    #[test]
    fn echoes_count_in_the_order_sent() {
        let (voices, me, room) = seated();
        for choice in [MUTED, OPEN, MUTED] {
            let telling = tell(&voices, me, choice);
            voices.answered(&telling);
        }
        voices.joined(me, seat(me, room, true, false));
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED, "the last mute isn't echoed yet");
        voices.joined(me, seat(me, room, true, false));
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN, "all echoed: unmuted elsewhere");
    }

    /// A mute whose echo never comes isn't waited for after a while. That doesn't open
    /// the microphone by itself (going quieter stays even if the server never had it);
    /// it says others may see you unmuted, and the server's next word is yours again.
    #[test]
    fn a_change_never_echoed_ends_after_a_while() {
        let (voices, me, room) = seated();
        let muting = tell(&voices, me, MUTED);
        // An older word, then the answer: the answer isn't the latest word.
        voices.joined(me, seat(me, room, false, false));
        voices.answered(&muting);
        let t0 = Instant::now();
        assert!(!voices.expire(t0 + Duration::from_secs(1)));
        assert_eq!(voices.choice(), MUTED);
        voices.joined(me, seat(me, room, true, true));
        assert_eq!(voices.choice(), DEAF, "deafened elsewhere meanwhile");
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED);

        assert!(!voices.out_of_step(), "still waiting");
        assert!(voices.expire(t0 + ECHO_WITHIN * 2), "not any more");
        assert_eq!(voices.choice(), MUTED, "nothing louder by itself");
        assert!(voices.out_of_step(), "others may see you unmuted: said so");
        voices.joined(me, seat(me, room, true, false));
        assert!(!voices.out_of_step(), "the server has the mute now");
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN, "the server's word again");
        assert!(!voices.out_of_step());
    }

    /// A mute the server wasn't told stays, says so at once, and is told again.
    #[test]
    fn a_mute_not_told_stays_and_is_told_again() {
        let (voices, me, room) = seated();
        let muting = tell(&voices, me, MUTED);
        voices.not_told(&muting);
        assert_eq!(voices.choice(), MUTED);
        assert!(voices.out_of_step());
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED, "the server's word isn't the choice");
        let again = voices.next_tell().expect("still to tell");
        assert_eq!(again.sent, MUTED);
        voices.answered(&again);
        assert!(!voices.out_of_step());
        assert!(voices.next_tell().is_none(), "told");
    }

    /// A mute whose request takes longer than the echo wait: it's still on its way, so an
    /// older unmuted word never counts as your choice meanwhile, however long it takes.
    #[test]
    fn a_slow_mute_keeps_the_microphone_off_throughout() {
        let (voices, me, room) = seated();
        let muting = tell(&voices, me, MUTED);
        let later = Instant::now() + ECHO_WITHIN * 3;
        assert!(!voices.expire(later), "unanswered: still on its way");
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED, "an older word doesn't unmute");
        voices.answered(&muting);
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED, "nor after the answer, unechoed");
        assert!(
            voices.expire(Instant::now() + ECHO_WITHIN * 2),
            "answered: waited"
        );
        assert_eq!(voices.choice(), MUTED);
    }

    /// A change that leaves the server showing what it did (Try again, or a mute while
    /// deafened) gets no echo: nothing waits for one, nor is it taken as not told.
    #[test]
    fn a_change_the_server_shows_already_waits_for_no_echo() {
        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        let again = again(&voices).expect("try again");
        voices.answered(&again);
        assert!(
            !voices.expire(Instant::now() + ECHO_WITHIN * 2),
            "nothing waited"
        );
        assert!(!voices.out_of_step());
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN, "unmuted elsewhere: counts at once");

        voices.joined(me, seat(me, room, true, true));
        let unmuting = tell(
            &voices,
            me,
            VoiceChoice {
                self_mute: false,
                self_deaf: true,
            },
        );
        voices.answered(&unmuting);
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(
            voices.choice(),
            OPEN,
            "undeafened elsewhere: counts at once"
        );
    }

    /// An unmute that didn't reach the server leaves you muted, and says so.
    #[test]
    fn an_unmute_not_told_says_so() {
        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        let unmuting = tell(&voices, me, OPEN);
        voices.not_told(&unmuting);
        assert_eq!(voices.choice(), MUTED, "still muted");
        assert_eq!(voices.louder_not_told(), Some(OPEN));
        assert!(!voices.out_of_step(), "others see you as you are");
        let again = again(&voices).unwrap();
        voices.answered(&again);
        assert_eq!(voices.louder_not_told(), None);
        assert_eq!(voices.choice(), OPEN);
    }

    /// An unmute that failed isn't sent later by itself, nor carried along by the next
    /// press or join: only Try again, or pressing unmute again, opens the microphone.
    #[test]
    fn an_unmute_not_told_never_opens_the_microphone_later() {
        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        let unmuting = tell(&voices, me, OPEN);
        voices.not_told(&unmuting);
        assert!(!voices.to_tell(), "nothing waits for the connection");
        assert!(voices.next_tell().is_none());
        // Deafening and undeafening again leaves you as you were: muted.
        for self_deaf in [true, false] {
            assert!(voices.choose(me, |c| VoiceChoice { self_deaf, ..c }));
            let telling = voices.next_tell().expect("a press");
            assert!(telling.sent.self_mute, "{:?}", telling.sent);
            voices.answered(&telling);
        }
        assert!(voices.begin_join(ChannelId::new()).telling.sent.self_mute);
    }

    /// Unmuting while the connection is away doesn't open the microphone whenever it
    /// comes back: it's said that it didn't work.
    #[test]
    fn an_unmute_pressed_offline_doesnt_open_the_microphone_once_back() {
        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        voices.forget();
        assert!(!voices.choose(me, |_| OPEN));
        voices.connected();
        voices.replace(me, vec![seat(me, room, true, false)]);
        voices.set_here(Some(room));
        assert!(!voices.to_tell());
        assert_eq!(voices.choice(), MUTED);
        assert!(voices.choose(me, |c| VoiceChoice {
            self_deaf: true,
            ..c
        }));
        assert!(voices.next_tell().is_some_and(|t| t.sent.self_mute));
    }

    /// You, muted in a room as the server knows, with the connection up.
    fn seated_muted() -> (Voices, UserId, ChannelId) {
        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        (voices, me, room)
    }

    /// Nothing is left that could open the microphone.
    fn stays_muted(voices: &Voices) {
        assert_eq!(voices.choice(), MUTED);
        assert!(voices.next_tell().is_none_or(|t| t.sent == MUTED));
        assert_eq!(voices.choice(), MUTED);
    }

    /// The connection drops and comes back, with your seat in `room` as `shown`.
    fn drop_and_return(voices: &Voices, me: UserId, room: ChannelId, shown: VoiceChoice) {
        voices.forget();
        assert_eq!(voices.choice(), MUTED, "nothing opens as it drops");
        voices.connected();
        voices.replace(me, vec![seat(me, room, shown.self_mute, shown.self_deaf)]);
        voices.set_here(Some(room));
    }

    /// Unmute pressed while moving to another room, and the connection drops before the
    /// join could tell it: it didn't take, and isn't sent once the connection is back.
    #[test]
    fn an_unmute_pressed_while_joining_is_over_when_the_connection_drops() {
        let (voices, me, _) = seated_muted();
        let studio = ChannelId::new();
        let ticket = voices.begin_join(studio);
        assert!(!voices.choose(me, |_| OPEN), "the join tells it");
        voices.forget();
        assert_eq!(voices.louder_not_told(), Some(OPEN), "it's said");
        voices.joined_room(
            me,
            studio,
            vec![seat(me, studio, true, false)],
            None,
            ticket,
        );
        assert_eq!(voices.louder_not_told(), Some(OPEN), "still");
        voices.connected();
        voices.replace(me, vec![seat(me, studio, true, false)]);
        voices.set_here(Some(studio));
        stays_muted(&voices);
    }

    /// The same for one pressed with the connection gone already, the join still on its
    /// way.
    #[test]
    fn an_unmute_pressed_offline_while_joining_is_over() {
        let (voices, me, _) = seated_muted();
        let studio = ChannelId::new();
        let ticket = voices.begin_join(studio);
        voices.forget();
        assert!(!voices.choose(me, |_| OPEN));
        assert_eq!(voices.louder_not_told(), Some(OPEN), "it's said");
        voices.connected();
        voices.joined_room(
            me,
            studio,
            vec![seat(me, studio, true, false)],
            None,
            ticket,
        );
        stays_muted(&voices);
    }

    /// Unmute pressed while a mute is on its way, and the connection drops: whatever
    /// became of the mute, the unmute isn't sent later.
    #[test]
    fn an_unmute_waiting_its_turn_is_over_when_the_connection_drops() {
        for answered in [true, false] {
            let (voices, me, room) = seated();
            let muting = tell(&voices, me, MUTED);
            assert!(voices.choose(me, |_| OPEN));
            drop_and_return(&voices, me, room, MUTED);
            match answered {
                true => voices.answered(&muting),
                false => voices.not_told(&muting),
            }
            stays_muted(&voices);
        }
    }

    /// Trying an unmute again is a press like any other.
    #[test]
    fn trying_again_is_over_when_the_connection_drops() {
        let (voices, me, room) = seated_muted();
        let unmuting = tell(&voices, me, OPEN);
        // Pressed again meanwhile: it waits its turn.
        voices.not_told(&unmuting);
        let retelling = again(&voices).expect("on its way");
        drop_and_return(&voices, me, room, MUTED);
        voices.not_told(&retelling);
        assert_ne!(again(&voices).map(|t| t.sent), Some(OPEN));
    }

    /// The server took an unmute as the connection dropped, and nobody heard of it. That
    /// you're unmuted is news once it's back, not a press.
    #[test]
    fn an_unmute_only_the_server_knows_of_opens_nothing_once_back() {
        for noticed_offline in [true, false] {
            let (voices, me, room) = seated_muted();
            let unmuting = tell(&voices, me, OPEN);
            if noticed_offline {
                voices.forget();
                voices.not_told(&unmuting);
            }
            drop_and_return(&voices, me, room, OPEN);
            if !noticed_offline {
                voices.not_told(&unmuting);
            }
            assert_eq!(voices.choice(), MUTED);
            assert_eq!(voices.next_tell().map(|t| t.sent), Some(MUTED));
        }
    }

    /// The server took an unmute, but its answer comes only once the connection was lost
    /// meanwhile: too late to open the microphone, so it's told you're muted.
    #[test]
    fn an_unmute_answered_after_the_connection_dropped_opens_nothing() {
        let (voices, me, room) = seated_muted();
        let unmuting = tell(&voices, me, OPEN);
        drop_and_return(&voices, me, room, MUTED);
        voices.answered(&unmuting);
        assert_eq!(voices.choice(), MUTED);
        assert_eq!(voices.next_tell().map(|t| t.sent), Some(MUTED));
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED, "nor does its echo");
    }

    /// Muted again while an unmute is on its way, and the connection drops: the server
    /// may have the unmute, so the mute is still told.
    #[test]
    fn a_mute_after_an_unmute_on_its_way_outlives_the_connection() {
        let (voices, me, room) = seated_muted();
        let unmuting = tell(&voices, me, OPEN);
        assert!(voices.choose(me, |_| MUTED));
        drop_and_return(&voices, me, room, OPEN);
        voices.not_told(&unmuting);
        assert_eq!(voices.choice(), MUTED);
        assert_eq!(voices.next_tell().map(|t| t.sent), Some(MUTED));
    }

    /// The same without a drop: the unmute's answer was lost, and its echo comes late.
    #[test]
    fn a_mute_after_an_unmute_that_may_have_arrived_is_told() {
        let (voices, me, room) = seated_muted();
        let unmuting = tell(&voices, me, OPEN);
        assert!(voices.choose(me, |_| MUTED));
        voices.not_told(&unmuting);
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED);
        assert_eq!(voices.next_tell().map(|t| t.sent), Some(MUTED));
    }

    /// The server refuses an unmute (timed out, say): that press is over, with nothing to
    /// try again. A mute made meanwhile still goes.
    #[test]
    fn a_refused_unmute_is_over() {
        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        let unmuting = tell(&voices, me, OPEN);
        voices.refused(&unmuting);
        assert_eq!(voices.choice(), MUTED);
        assert_eq!(voices.louder_not_told(), None);
        assert!(!voices.to_tell() && !voices.out_of_step());
        assert_eq!(again(&voices).map(|t| t.sent), Some(MUTED));

        let (voices, me, _) = seated();
        let undeafening = tell(&voices, me, OPEN);
        assert!(voices.choose(me, |_| MUTED));
        voices.refused(&undeafening);
        assert!(voices.to_tell());
        assert_eq!(voices.next_tell().map(|t| t.sent), Some(MUTED));
    }

    /// An unmute that failed as the connection dropped: the call may go on without it,
    /// and stays silent.
    #[test]
    fn losing_the_connection_opens_nothing() {
        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        let unmuting = tell(&voices, me, OPEN);
        voices.forget();
        assert_eq!(voices.choice(), MUTED);
        voices.not_told(&unmuting);
        assert_eq!(voices.choice(), MUTED);
        assert_eq!(voices.louder_not_told(), Some(OPEN));
        voices.leave_here(me);
        assert_eq!(voices.choice(), MUTED, "nor does the next call");
    }

    /// Once the server has your leave (its echo), or the leave failed, its words on
    /// your seat count again: rejoined from another device, this one follows it.
    #[test]
    fn after_the_leave_your_seat_from_another_device_counts() {
        let (voices, me, room) = seated();
        voices.set_here(Some(room));
        voices.leave_here(me);
        voices.left_channel(me, room);
        voices.joined(me, seat(me, room, true, false));
        assert_eq!(voices.choice(), MUTED, "the echo came: counts");

        let (voices, me, room) = seated();
        voices.set_here(Some(room));
        voices.leave_here(me);
        voices.joined(me, seat(me, room, true, false));
        assert_eq!(voices.choice(), OPEN, "from before the leave");
        voices.leave_failed();
        voices.joined(me, seat(me, room, true, false));
        assert_eq!(voices.choice(), MUTED, "the leave failed: counts");
        voices.set_here(Some(room));
        assert_eq!(voices.here(), None, "still out on this device");
    }

    /// A join's answer that's stale (the seat moved on) says nothing of what the server
    /// has from you.
    #[test]
    fn a_stale_joins_answer_changes_nothing_of_yours() {
        let (voices, me, room) = seated();
        voices.set_here(Some(room));
        let muting = tell(&voices, me, MUTED);
        voices.not_told(&muting);
        assert!(voices.out_of_step());
        let other = ChannelId::new();
        let ticket = voices.begin_join(other);
        voices.set_here(None);
        voices.joined_room(me, other, vec![seat(me, other, false, false)], None, ticket);
        assert!(voices.out_of_step(), "still not told");
        assert_eq!(voices.choice(), MUTED);
    }

    /// Offline, the server's word on your seat is forgotten with everyone else's: a
    /// change made then is kept, not sent (nor failed).
    #[test]
    fn offline_a_change_is_kept_not_sent() {
        let (voices, me, _room) = seated();
        voices.forget();
        assert!(!voices.choose(me, |_| MUTED), "nothing to tell");
        assert!(voices.next_tell().is_none());
        assert_eq!(voices.choice(), MUTED);
    }

    /// When the wait for an echo ends, the server's word counts again where it agrees
    /// with you; where it doesn't, the change is said not told and is told again,
    /// never opening the microphone.
    #[test]
    fn when_the_wait_ends_a_disagreeing_server_says_what_wasnt_told() {
        let (voices, me, room) = seated();
        let muting = tell(&voices, me, MUTED);
        voices.answered(&muting);
        let ended = Instant::now() + ECHO_WITHIN * 2;
        assert!(voices.expire(ended), "no echo came");
        assert!(!voices.out_of_step(), "the server agrees: nothing failed");
        assert_eq!(voices.louder_not_told(), None);
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN, "its word counts again");

        let (voices, me, room) = seated();
        voices.joined(me, seat(me, room, true, false));
        let unmuting = tell(&voices, me, OPEN);
        voices.answered(&unmuting);
        voices.joined(me, seat(me, room, true, false));
        assert!(voices.expire(Instant::now() + ECHO_WITHIN * 2));
        assert_eq!(voices.choice(), MUTED, "the server says muted");
        assert_eq!(voices.louder_not_told(), Some(OPEN), "Couldn't unmute");
        assert_eq!(again(&voices).map(|t| t.sent), Some(OPEN), "Try again");
    }

    /// A late echo from the room you're moving out of doesn't make the join's answer
    /// for the new room look old.
    #[test]
    fn a_late_word_from_the_old_room_doesnt_beat_the_joins_answer() {
        let (voices, me, old) = seated();
        let new = ChannelId::new();
        let ticket = voices.begin_join(new);
        voices.joined(me, seat(me, old, true, false));
        voices.joined_room(me, new, vec![seat(me, new, false, false)], None, ticket);
        assert_eq!(voices.of(me).map(|s| s.channel_id), Some(new));
    }

    /// The join's answer is the server's word on your seat too: it goes the same way
    /// as the gateway's (counted only toward quieter while a change is to tell).
    #[test]
    fn the_joins_answer_is_the_servers_word_on_your_seat() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.connected();
        let ticket = voices.begin_join(room);
        assert_eq!(ticket.telling.sent, OPEN, "the join carries the choice");
        assert!(
            !voices.choose(me, |_| MUTED),
            "the join tells it once there"
        );
        voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
        assert_eq!(voices.choice(), MUTED, "held against the join's word");
        assert!(voices.of(me).unwrap().self_mute, "shown muted");
        let after = voices.next_tell().expect("to tell");
        assert_eq!(after.sent, MUTED);

        let voices = Voices::default();
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, vec![seat(me, room, true, true)], None, ticket);
        let deaf = VoiceChoice {
            self_mute: false,
            self_deaf: true,
        };
        assert_eq!(voices.choice(), deaf, "deafened on the server: here too");
    }

    /// Join muted: the new seat starts muted, and the call you're leaving isn't muted
    /// on the way (nor locally quieter); once there, muted is your choice, as after
    /// pressing mute.
    #[test]
    fn joining_muted_mutes_only_the_new_seat() {
        let (voices, me, _old) = seated();
        let new = ChannelId::new();
        let ticket = voices.begin_join_as(new, true);
        assert_eq!(ticket.telling.sent, MUTED, "the join asks for muted");
        assert_eq!(voices.choice(), OPEN, "the old call isn't muted meanwhile");
        voices.joined_room(me, new, vec![seat(me, new, true, false)], None, ticket);
        assert_eq!(voices.choice(), MUTED, "muted in the new call");
        voices.joined(me, seat(me, new, true, false));
        assert_eq!(voices.choice(), MUTED, "and its echo makes it your choice");
    }

    /// The answer is enough to make muted your choice: moving on before the gateway has
    /// said the seat is yours takes the mute along.
    #[test]
    fn joined_muted_and_moving_on_at_once_stays_muted() {
        let (voices, me, _old) = seated();
        let (first, next) = (ChannelId::new(), ChannelId::new());
        let ticket = voices.begin_join_as(first, true);
        voices.joined_room(me, first, vec![seat(me, first, true, false)], None, ticket);
        let ticket = voices.begin_join(next);
        let there = seat(me, next, ticket.telling.sent.self_mute, false);
        voices.joined(me, seat(me, first, true, false));
        voices.joined_room(me, next, vec![there], None, ticket);
        voices.joined(me, there);
        assert_eq!(voices.choice(), MUTED);
        assert!(there.self_mute, "and everyone sees it");
    }

    /// Unmute pressed while a join muted is on its way is for the new seat: the answer
    /// doesn't take it back.
    #[test]
    fn an_unmute_pressed_while_joining_muted_counts() {
        let (voices, me, _old) = seated();
        let new = ChannelId::new();
        let ticket = voices.begin_join_as(new, true);
        assert!(!voices.choose(me, |_| OPEN), "the join tells it once there");
        voices.joined_room(me, new, vec![seat(me, new, true, false)], None, ticket);
        assert_eq!(voices.next_tell().map(|t| t.sent), Some(OPEN));
    }

    /// Join muted, with the server's words on the new seat before its answer or after it,
    /// and `presses` meanwhile: deafen (or hear again) before the first of the two,
    /// between them or after both. In the end you hear again; whether you were muted
    /// throughout, here and for the server.
    fn stays_muted_joining(deafened: bool, words_first: bool, presses: &[(usize, bool)]) -> bool {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        let deafen = |self_deaf| voices.choose(me, |c| VoiceChoice { self_deaf, ..c });
        voices.connected();
        voices.replace(me, Vec::new());
        voices.set_here(None);
        deafen(deafened);
        let ticket = voices.begin_join_as(room, true);
        let first = seat(me, room, true, deafened);
        let (mut shown, mut echoes, mut muted) = (first, Vec::new(), true);
        let mut answered = false;
        for step in 0..4 {
            match step {
                0 => {}
                3 => {
                    echoes.drain(..).for_each(|echo| voices.joined(me, echo));
                    deafen(false);
                }
                _ if words_first == (step == 1) => {
                    voices.joined(me, first);
                    voices.set_here(Some(room));
                }
                _ => {
                    voices.joined_room(me, room, vec![first], None, ticket);
                    answered = true;
                }
            }
            for (_, deaf) in presses.iter().filter(|(at, _)| *at == step) {
                deafen(*deaf);
            }
            while answered && let Some(telling) = voices.next_tell() {
                voices.answered(&telling);
                let sent = telling.sent;
                let now = seat(me, room, sent.self_mute || sent.self_deaf, sent.self_deaf);
                if now != shown {
                    echoes.push(now);
                    shown = now;
                }
            }
            muted &= shown.self_mute;
            muted &= voices.here().is_none() || voices.choice() != OPEN;
        }
        echoes.drain(..).for_each(|echo| voices.joined(me, echo));
        muted && voices.choice() == MUTED && shown.self_mute
    }

    /// Whether you were deafened before a join muted, deafen while it's on its way or
    /// after, and wherever you hear again: you're still muted.
    #[test]
    fn joined_muted_you_hear_again_muted_whenever_you_deafened() {
        let mut opened = Vec::new();
        for words_first in [false, true] {
            let mut check = |deafened, presses: &[(usize, bool)]| {
                if !stays_muted_joining(deafened, words_first, presses) {
                    opened.push((deafened, words_first, presses.to_vec()));
                }
            };
            check(true, &[]);
            for deafen in 0..3 {
                check(true, &[(deafen, false)]);
                check(false, &[(deafen, true)]);
                for hear in deafen..3 {
                    check(false, &[(deafen, true), (hear, false)]);
                }
            }
        }
        assert!(opened.is_empty(), "{}: {opened:#?}", opened.len());
    }

    /// Unmute pressed while a join muted is on its way, and lost with the connection, is
    /// over, which is said; the next join doesn't carry it either.
    #[test]
    fn an_unmute_lost_while_joining_muted_is_over() {
        let (voices, me, _old) = seated();
        let (first, next) = (ChannelId::new(), ChannelId::new());
        let ticket = voices.begin_join_as(first, true);
        voices.choose(me, |_| OPEN);
        voices.forget();
        voices.joined_room(me, first, vec![seat(me, first, true, false)], None, ticket);
        assert_eq!(voices.choice(), MUTED);
        assert_eq!(voices.louder_not_told(), Some(OPEN));
        assert_eq!(voices.begin_join(next).telling.sent, MUTED);
    }

    /// A join muted that fails leaves you as you were: unmuted where you are, and the
    /// next plain join carries no mute.
    #[test]
    fn a_failed_join_muted_leaves_no_mute_behind() {
        let (voices, _me, _old) = seated();
        let new = ChannelId::new();
        let ticket = voices.begin_join_as(new, true);
        assert!(voices.join_ended(new, &ticket));
        assert_eq!(voices.choice(), OPEN);
        assert_eq!(voices.begin_join(new).telling.sent, OPEN);
    }

    /// A join that fails leaves nothing behind: the next one carries your latest
    /// choice, made since.
    #[test]
    fn a_failed_join_leaves_only_your_latest_choice() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.choose(me, |_| MUTED);
        let ticket = voices.begin_join(room);
        assert!(!voices.choose(me, |_| OPEN));
        assert!(voices.join_ended(room, &ticket));
        assert!(voices.next_tell().is_none(), "no seat");
        voices.choose(me, |_| MUTED);
        assert_eq!(voices.begin_join(room).telling.sent, MUTED);
    }

    /// Leaving drops what was on its way for the seat, and the server's word on the
    /// room you're leaving doesn't count as your choice.
    #[test]
    fn leaving_forgets_what_was_on_its_way() {
        let (voices, me, room) = seated();
        voices.set_here(Some(room));
        let muting = tell(&voices, me, MUTED);
        voices.leave_here(me);
        voices.answered(&muting);
        assert!(!voices.out_of_step());
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), MUTED, "your choice stays");
        let ticket = voices.begin_join(ChannelId::new());
        assert_eq!(ticket.telling.sent, MUTED);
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
            share_max_kbps: None,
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
        assert_eq!(voices.heard(), None);
        voices.replace(me, Vec::new());
        assert!(voices.seats_known(), "the reconnect's snapshot");
        assert_eq!(voices.heard().map(|heard| heard.snapshot), Some(2));
    }

    /// Undeafening while the deafen's echo is still on its way: the echo lands before the
    /// undeafen's answer. It's older than the undeafen (it's this device's own earlier
    /// change), so the answer still counts: undeafened at once, not one echo later.
    #[test]
    fn an_echo_of_your_own_earlier_change_doesnt_hold_back_a_later_answer() {
        let (voices, me, room) = seated();
        let deafening = tell(&voices, me, DEAF);
        voices.answered(&deafening);
        let undeafening = tell(&voices, me, OPEN);
        voices.joined(me, seat(me, room, true, true));
        voices.answered(&undeafening);
        assert_eq!(voices.choice(), OPEN, "at once");
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN);
    }

    /// Seen in CI: the connection's seat snapshot, taken before the join, arrived after
    /// it (behind a slow frame), while a mute was on its way and an unmute was pressed.
    /// Its "no seat of yours" wiped the unmute, and the mute's echo then settled you
    /// muted. It's older than the join: it says nothing of your seat.
    #[test]
    fn a_seat_snapshot_older_than_the_join_keeps_a_press_on_its_way() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.connected();
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
        let muting = tell(&voices, me, MUTED);
        assert!(
            voices.choose(me, |_| OPEN),
            "pressed while the mute is on its way"
        );
        // The snapshot from before the join, then its seat word (none here).
        voices.replace(me, Vec::new());
        voices.set_here(None);
        assert_eq!(
            voices.of(me).map(|s| s.channel_id),
            Some(room),
            "still shown seated"
        );
        voices.answered(&muting);
        let unmuting = voices.next_tell().expect("the unmute is still to send");
        assert_eq!(unmuting.sent, OPEN);
        // The join's own word, the mute's echo, the unmute's answer and echo.
        voices.joined(me, seat(me, room, false, false));
        voices.joined(me, seat(me, room, true, false));
        voices.answered(&unmuting);
        voices.joined(me, seat(me, room, false, false));
        assert_eq!(voices.choice(), OPEN, "the last press wins");
    }

    /// A word that you have no seat, while this device holds one, doesn't discard a mute
    /// on its way or still to tell; the server confirming the seat is gone does. An unmute
    /// was over when the connection dropped, whichever came last.
    #[test]
    fn a_word_without_your_seat_keeps_a_mute_until_the_seat_is_confirmed_gone() {
        for (first, then) in [(OPEN, MUTED), (MUTED, OPEN)] {
            let (voices, me, room) = seated();
            voices.joined(me, seat(me, room, !first.self_mute, false));
            let _telling = tell(&voices, me, first);
            assert!(voices.choose(me, |_| then));
            // A new connection's snapshot without your seat.
            voices.forget();
            voices.connected();
            voices.replace(me, Vec::new());
            {
                let state = voices.lock();
                assert!(state.mine.unsent, "still to tell");
                assert_eq!(state.mine.wanted, MUTED, "after {then:?}");
                assert_eq!(state.mine.unechoed.len(), 1, "the first is still awaited");
            }
            // Its seat word: none on this device. Now it's gone.
            voices.set_here(None);
            let state = voices.lock();
            assert!(!state.mine.unsent && state.mine.unechoed.is_empty());
            assert_eq!(state.choice(), MUTED, "for the next join too");
        }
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

    /// Out and in again at once: the word that the old seat is gone comes after the join's
    /// answer, and doesn't put you out of the new one.
    #[test]
    fn the_word_on_the_seat_you_left_doesnt_end_the_next() {
        let (voices, me, room) = seated();
        let first = voices.stay();
        voices.leave_here(me);
        let ticket = voices.begin_join(room);
        let seats = vec![seat(me, room, false, false)];
        voices.joined_room(me, room, seats, None, ticket);
        let stay = voices.stay();
        assert!(stay > first);
        assert_eq!(voices.stay_spoken_of(), None, "its word is to come");
        voices.set_here(None);
        assert_eq!(voices.here_now(), (Some(room), stay));
        assert_eq!(voices.stay_spoken_of(), None);
        voices.set_here(Some(room));
        assert_eq!(voices.here_now(), (Some(room), stay));
        assert_eq!(voices.stay_spoken_of(), Some(stay));
        voices.set_here(None);
        assert_eq!(voices.here(), None, "that one counts");
    }

    /// The words on both seats came before they could be told apart, and the leave between them
    /// never reached the server: that you have none any more still counts.
    #[test]
    fn a_seat_taken_from_you_counts_after_a_leave_that_failed() {
        let (me, a, b) = (UserId::new(), ChannelId::new(), ChannelId::new());
        let voices = Voices::default();
        voices.connected();
        voices.replace(me, vec![]);
        voices.set_here(None);
        let join = |room| {
            let ticket = voices.begin_join(room);
            let seats = vec![seat(me, room, false, false)];
            (room, seats, ticket)
        };
        let answered = |(room, seats, ticket)| voices.joined_room(me, room, seats, None, ticket);
        answered(join(a));
        voices.leave_here(me);
        voices.set_here(Some(a));
        voices.leave_failed();
        let joining = join(b);
        voices.set_here(Some(b));
        answered(joining);
        assert_eq!(voices.here(), Some(b));
        voices.set_here(None);
        assert_eq!(voices.here(), None, "removed");
    }

    /// The leave never reached the server. The word on the seat comes before the join's answer:
    /// what follows it is of the stay that begins with that.
    #[test]
    fn what_follows_the_new_seats_word_is_of_the_new_stay() {
        let (voices, me, room) = seated();
        voices.leave_here(me);
        voices.leave_failed();
        let ticket = voices.begin_join(room);
        voices.set_here(Some(room));
        let spoken_of = voices.stay_spoken_of();
        let seats = vec![seat(me, room, false, false)];
        voices.joined_room(me, room, seats, None, ticket);
        assert_eq!(voices.here(), Some(room));
        assert_eq!(spoken_of, Some(voices.stay()));
        assert_eq!(voices.stay_spoken_of(), Some(voices.stay()));
    }

    /// Nor does a lost connection begin another stay, or joining where you are.
    #[test]
    fn a_seat_you_keep_is_one_stay() {
        let (voices, me, room) = seated_muted();
        let stay = voices.stay();
        drop_and_return(&voices, me, room, MUTED);
        assert_eq!(voices.here_now(), (Some(room), stay));
        let ticket = voices.begin_join(room);
        let seats = vec![seat(me, room, false, false)];
        voices.joined_room(me, room, seats, None, ticket);
        assert_eq!(voices.here_now(), (Some(room), stay));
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

    /// The gateway said where your seat went (here: gone again) before the join's answer
    /// came: the answer is older, and doesn't bring the seat back.
    #[test]
    fn a_joins_answer_older_than_the_gateway_doesnt_bring_your_seat_back() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        let ticket = voices.begin_join(room);
        voices.joined(me, seat(me, room, false, false));
        voices.left_channel(me, room);
        voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
        assert!(voices.of(me).is_none(), "the gateway's later word stands");
    }

    /// Who the gateway spoke of since the join began is as it said: the answer may be older,
    /// and whatever changed after it comes over the gateway too. Of anyone else the answer
    /// tells.
    #[test]
    fn a_joins_answer_undoes_nothing_the_gateway_said_of_others_meanwhile() {
        let (me, room, other) = (UserId::new(), ChannelId::new(), ChannelId::new());
        let [came, left, muted, moved, told, gone] = [(); 6].map(|()| UserId::new());
        let sits = |who| seat(who, room, false, false);
        let voices = Voices::default();
        voices.connected();
        voices.replace(me, [left, muted, moved].map(sits).to_vec());
        // Before the join: the answer is newer.
        voices.joined(me, sits(gone));

        let ticket = voices.begin_join(room);
        voices.joined(me, sits(came));
        voices.left_channel(left, room);
        voices.joined(me, seat(muted, room, true, false));
        voices.joined(me, seat(moved, other, false, false));
        let answer = [me, left, muted, moved, told].map(sits).to_vec();
        voices.joined_room(me, room, answer, None, ticket);

        assert_eq!(voices.of(came), Some(sits(came)));
        assert_eq!(voices.of(left), None);
        assert!(voices.of(muted).unwrap().self_mute);
        assert_eq!(voices.of(moved).unwrap().channel_id, other);
        assert_eq!(voices.of(told), Some(sits(told)));
        assert_eq!(voices.of(gone), None);
        assert_eq!(voices.of(me), Some(sits(me)));

        // The next join's answer is newer than all that.
        let ticket = voices.begin_join(room);
        voices.joined_room(me, room, vec![sits(me)], None, ticket);
        assert_eq!(voices.of(came), None);
    }

    /// The connection dropped and came back during the join: everyone in its snapshot is as
    /// that says, and whoever isn't in it isn't there.
    #[test]
    fn a_joins_answer_undoes_nothing_of_a_snapshot_that_came_meanwhile() {
        let (me, room) = (UserId::new(), ChannelId::new());
        let [came, left] = [(); 2].map(|()| UserId::new());
        let sits = |who| seat(who, room, false, false);
        let voices = Voices::default();
        voices.connected();
        voices.replace(me, vec![sits(left)]);
        let ticket = voices.begin_join(room);
        voices.forget();
        voices.connected();
        voices.replace(me, vec![sits(came), sits(me)]);
        voices.joined_room(me, room, vec![sits(me), sits(left)], None, ticket);
        assert_eq!(voices.of(came), Some(sits(came)));
        assert_eq!(voices.of(left), None);
        assert_eq!(voices.of(me), Some(sits(me)));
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
