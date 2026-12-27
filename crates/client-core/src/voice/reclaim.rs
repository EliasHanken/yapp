//! Your call outlives a restart of the server (`voice.reclaim.v1`, ADR-0013). The media
//! server lets it go on, but the server forgot who sits where, so back online this
//! device asks for its seat again, as muted and deafened as you are, and with your share. Meanwhile the call
//! stays as it is.
//!
//! Only a call that never stopped goes on like this. If it did stop, or the server
//! doesn't give the seat back, you're out and told so ([`ClientEvent::CallLostToRestart`]):
//! joining again, and opening your microphone there, takes a press.

use std::sync::Arc;
use std::time::{Duration, Instant};

use yapp_domain::ChannelId;
use yapp_protocol::http::ReclaimVoiceRequest;
#[cfg(feature = "testing")]
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::ShareSlot;

use super::{
    JoinTicket, Joining, Voices, expire_echoes_later, give_up_seat, learn_unknown, tell,
    voice_changed,
};
use crate::api::ApiError;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// Waits between asking again when the server couldn't answer, doubling up to the longest.
/// It says no once its moment for this is over.
const AGAIN_FIRST: Duration = Duration::from_millis(250);
const AGAIN_LONGEST: Duration = Duration::from_secs(2);

/// How often to look whether the seats have come: they follow `ready` at once.
const SEATS_SOON: Duration = Duration::from_millis(20);

/// How long after a restart others may still be on their way back: the server's moment for
/// it, from when it started, so a little longer than needed.
const OTHERS_BACK_WITHIN: Duration = Duration::from_secs(20);

/// How long after a restart someone who watched a screen all through it may not have said so
/// again (`voice.company.v1`): the server's moment for coming back, and time to say it.
const WATCHERS_BACK_WITHIN: Duration = Duration::from_secs(25);

/// What a `ready` means for the call this device is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AfterReady {
    /// Nothing: no call here, or the server kept the seat.
    AsBefore,
    /// The server restarted, and the call in this room goes on: ask for the seat.
    AskBack(ChannelId),
    /// The server restarted, and the call in this room had stopped. You're out.
    Over(ChannelId),
}

/// Asking for the seat back, now.
#[derive(Debug)]
enum Ask {
    Now(JoinTicket),
    /// The seats haven't come on this connection: one of your other devices may have yours.
    SeatsFirst,
    /// It isn't wanted any more: you left, sat down elsewhere, or went offline, and the
    /// next `ready` sees to it.
    NotNow,
}

impl Voices {
    /// The server names its `run` in `ready`; this device's call is up in `call_up`.
    pub(super) fn server_run(
        &self,
        run: Option<&str>,
        call_up: Option<ChannelId>,
        now: Instant,
    ) -> AfterReady {
        let mut state = self.lock();
        let run = run.map(str::to_owned);
        // An older server names none: it takes everyone out, as it always did.
        let restarted = run.is_some() && run != state.run;
        state.run = run;
        if restarted {
            state.seat_may_come = None;
            state.run_heard_of = Some(now);
        }
        let Some(here) = state.here else {
            state.reclaiming = None;
            return AfterReady::AsBefore;
        };
        if !restarted && state.reclaiming.is_none() {
            return AfterReady::AsBefore;
        }
        if call_up != Some(here) {
            state.call_lost(here);
            return AfterReady::Over(here);
        }
        state.reclaiming = Some(here);
        // Said again only with the seat: until then what was held back isn't let in.
        state.held_back = state.held_back_before.take();
        state.others_back_by = Some(now + OTHERS_BACK_WITHIN);
        AfterReady::AskBack(here)
    }

    /// Ask for the seat in `channel` back, on the connection it was found lost on.
    fn begin_reclaim(&self, channel: ChannelId, connection: u64) -> Ask {
        let mut state = self.lock();
        let wanted = state.reclaiming == Some(channel) && state.here == Some(channel);
        if !wanted || !state.on(connection) {
            return Ask::NotNow;
        }
        if state.snapshot_due {
            return Ask::SeatsFirst;
        }
        Ask::Now(state.begin_join(channel, false))
    }

    /// Your seat, on any device, once the seats have come on `connection`; `None` until
    /// then, and `Some(None)` if there's none, or that connection is gone.
    fn seat_on(&self, connection: u64) -> Option<Option<ChannelId>> {
        let state = self.lock();
        if !state.on(connection) {
            return Some(None);
        }
        (!state.snapshot_due).then(|| state.mine.server.map(|s| s.channel_id))
    }

    /// The seat asked back isn't coming, or the call stopped before it did: you're out.
    /// Returns the room, or `None` if none was being asked back, or another of your
    /// devices has your seat.
    fn not_reclaimed(&self) -> Option<ChannelId> {
        let mut state = self.lock();
        let channel = state.reclaiming.take()?;
        if state.mine.server.is_some() {
            return None;
        }
        state.call_lost(channel);
        Some(channel)
    }

    #[cfg(feature = "testing")]
    pub(crate) fn restarted_for_tests(&self, me: yapp_domain::UserId, seats: Vec<VoiceStateDto>) {
        self.connected();
        self.replace(me, seats);
        let mut state = self.lock();
        state.others_back_by = Some(Instant::now() + OTHERS_BACK_WITHIN);
        state.run_heard_of = Some(Instant::now());
    }

    /// Others who were in the call with you may still be on their way back into it.
    pub(crate) fn others_coming_back(&self, now: Instant) -> bool {
        self.lock().others_coming_back(now)
    }
}

impl Voices {
    /// How long somebody may still watch a screen without being named, because the server may
    /// have restarted just before this app first heard of its run: `None` once everyone had
    /// their time. It goes by the server and not by the call, so it's as true for whoever
    /// joins one only now, or has just started the app.
    pub(crate) fn watchers_back_in(&self, now: Instant) -> Option<Duration> {
        let by = self.lock().run_heard_of? + WATCHERS_BACK_WITHIN;
        by.checked_duration_since(now)
            .filter(|left| !left.is_zero())
    }
}

impl super::State {
    /// The call in `channel` is over for this device. A seat there the server gives back
    /// too late doesn't bring it back.
    fn call_lost(&mut self, channel: ChannelId) {
        self.out();
        self.left = Some(channel);
    }

    /// See [`Voices::others_coming_back`].
    pub(super) fn others_coming_back(&self, now: Instant) -> bool {
        self.others_back_by.is_some_and(|by| now < by)
    }

    /// Still on `connection`.
    fn on(&self, connection: u64) -> bool {
        self.online && self.connections == connection
    }
}

/// The server said `ready`, in its `run`: with a call here and another run than before, ask
/// for the seat, or say that the call is over.
pub(crate) fn ready(sh: &Arc<Shared>, run: Option<&str>) {
    let (connection, now) = (sh.voice.connection(), Instant::now());
    let after = sh.voice.server_run(run, sh.calls.up_in(), now);
    if let Some(left) = sh.voice.watchers_back_in(now) {
        crate::spawning::spawn(say_watchers_are_back(sh.clone(), left));
    }
    match after {
        AfterReady::AsBefore => {}
        AfterReady::Over(channel) => {
            voice_changed(sh);
            crate::spawning::spawn(say_lost(sh.clone(), channel, connection));
        }
        AfterReady::AskBack(channel) => {
            crate::spawning::spawn(ask_back(sh.clone(), channel, connection));
            // What waits for everyone to be back looks again then.
            let sh = sh.clone();
            crate::spawning::spawn(async move {
                tokio::time::sleep(OTHERS_BACK_WITHIN).await;
                voice_changed(&sh);
            });
        }
    }
}

/// Once everyone had their time to say what they watch, that nobody is named means nobody:
/// whoever is in a call looks again.
async fn say_watchers_are_back(sh: Arc<Shared>, left: Duration) {
    tokio::select! {
        () = sh.cancel.cancelled() => {}
        () = tokio::time::sleep(left) => {
            if sh.voice.here().is_some() {
                voice_changed(&sh);
            }
        }
    }
}

/// This device's call stopped: with its seat not back yet, that's the end of it.
pub(crate) fn call_stopped(sh: &Arc<Shared>) {
    if let Some(channel) = sh.voice.not_reclaimed() {
        voice_changed(sh);
        crate::spawning::spawn(say_lost(sh.clone(), channel, sh.voice.connection()));
    }
}

/// Say that the call in `channel_id` was lost, unless you went on with it on another device,
/// which is why it stopped here: the seats tell.
async fn say_lost(sh: Arc<Shared>, channel_id: ChannelId, connection: u64) {
    let seat = loop {
        match sh.voice.seat_on(connection) {
            Some(seat) => break seat,
            None => tokio::time::sleep(SEATS_SOON).await,
        }
    };
    if seat.is_none() {
        let _ = (sh.events).send(ClientEvent::CallLostToRestart { channel_id });
    }
}

async fn ask_back(sh: Arc<Shared>, channel: ChannelId, connection: u64) {
    let mut again = AGAIN_FIRST;
    loop {
        // In turn with joins, leaves and changes, as a join.
        let turn = sh.voice.turn().lock().await;
        let ticket = match sh.voice.begin_reclaim(channel, connection) {
            Ask::Now(ticket) => ticket,
            Ask::NotNow => return,
            Ask::SeatsFirst => {
                drop(turn);
                tokio::time::sleep(SEATS_SOON).await;
                continue;
            }
        };
        let joining = Joining {
            sh: &sh,
            channel,
            ticket,
        };
        let req = ReclaimVoiceRequest {
            self_mute: ticket.telling.sent.self_mute,
            self_deaf: ticket.telling.sent.self_deaf,
            sharing: sh.calls.share_going_on(ShareSlot::First),
            second_share: sh.calls.share_going_on(ShareSlot::Second),
            only_sound: sh.calls.only_sound_going_on(),
        };
        let offers = sh.calls.direct_offers();
        match sh.api.reclaim_voice(channel, &req).await {
            Ok(back) => {
                learn_unknown(&sh, back.states.iter().map(|s| s.user_id));
                let me = sh.user.id;
                (sh.voice).joined_room(me, channel, back.states, None, ticket);
                drop(joining);
                expire_echoes_later(&sh);
                voice_changed(&sh);
                // What the server offered before it restarted is over.
                sh.calls.direct_with_seat(channel, back.direct, offers);
                // Left while asking, with the gateway's word on the seat here already.
                give_up_seat(&sh);
                // Changed while asking.
                if let Err(e) = tell(&sh).await {
                    tracing::warn!(error = %e, "telling the server a change made while taking a seat back failed");
                }
                return;
            }
            Err(e) if is_no(&e) => {
                drop(joining);
                tracing::info!(error = %e, "the server didn't give the seat back after its restart");
                call_stopped(&sh);
                return;
            }
            Err(e) => {
                tracing::debug!(error = %e, "asking for the seat back failed; trying again");
            }
        }
        drop(joining);
        drop(turn);
        tokio::time::sleep(again).await;
        again = (again * 2).min(AGAIN_LONGEST);
    }
}

/// The server's answer is no. Anything else may be over soon: it's still starting, or this
/// connection just dropped.
fn is_no(e: &ApiError) -> bool {
    matches!(
        e,
        ApiError::Status {
            status: 403 | 404,
            ..
        }
    )
}

impl ClientHandle {
    /// The server restarted, and others who were in your call may still be coming back into
    /// it: who's missing hasn't left, and who turns up isn't new.
    pub fn others_coming_back(&self) -> bool {
        self.shared.voice.others_coming_back(Instant::now())
    }

    /// Whether who is in voice ([`Self::voice_in`]) is all of them: known, and nobody is
    /// still coming back after a restart. Until then someone missing says nothing.
    pub fn voice_complete(&self) -> bool {
        self.voice_known() && !self.others_coming_back()
    }
}

#[cfg(test)]
mod tests;
