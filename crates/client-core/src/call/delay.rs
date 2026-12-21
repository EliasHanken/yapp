//! Each person's delay in your call (fast voice slice 2a, docs/plans/2026-12-20-fast-voice.md
//! "Ping on tiles"): about how long their voice takes to reach you, network and buffer,
//! for the number on their tile, and your own round trip for yours. Devices aren't in
//! it (what the microphone and speakers add is the OS's to say).
//!
//! Through the media server, someone's voice goes half their round trip up and half
//! yours down, then waits in this device's jitter buffer for their stream: their round
//! trip / 2 + yours / 2 + the buffer. In a direct call it's the pair's round trip / 2 +
//! the buffer. Their round trip only their app measures, so each app in a call reports
//! its own ([`Reporter`], `PUT /v1/voice/ping`, about every 5 s while connected), and
//! the server sends the room's figures to the devices seated in it (`voice.pings`,
//! [`received_pings`]). The rest comes from the call's own samples ([`super::stats`]).
//!
//! Others' figures are untrusted numbers: the server keeps them within 0–5 s, and they
//! are only ever numbers here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::ErrorCode;
use yapp_protocol::ping::{MAX_RTT_MS, REPORT_EVERY_S, VoicePingDto, VoicePingRequest};

use super::{BoxFuture, CallState};
use crate::api::ApiError;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// How often your own round trip is reported while a call is up.
const REPORT_EVERY: Duration = Duration::from_secs(REPORT_EVERY_S);

/// Which way a call's audio goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPath {
    /// Through the media server (the SFU), as every group call does.
    Relay,
    /// Device to device; `same_network` when both ends are on one local network (the
    /// connection's addresses are both the devices' own).
    Direct { same_network: bool },
}

/// About how long one person's voice takes to reach you.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersonDelay {
    pub user: UserId,
    /// Network and buffer, devices left out ([`delay_of`] says how it adds up). `None`
    /// until each part has been measured: their round trip (from their app), yours,
    /// and the buffer (once they've been heard in this call).
    pub delay: Option<Duration>,
    /// Their round trip to the media server, as their app reported it.
    pub their_round_trip: Option<Duration>,
    /// How long their audio waits in this device's jitter buffer, as last measured
    /// while they were heard.
    pub jitter_buffer: Option<Duration>,
}

/// The delays in your call: what [`ClientHandle::voice_delays`] gives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceDelays {
    /// Your own round trip: to the media server, or in a direct call to the other
    /// person. The number on your own tile.
    pub round_trip: Option<Duration>,
    /// Which way the audio goes, if known.
    pub path: Option<CallPath>,
    /// Everyone else in your call, by user id.
    pub people: Vec<PersonDelay>,
}

/// About how long someone's voice takes to reach you over `path`, from your round
/// trip, theirs and your jitter buffer for them; `None` without every part it needs.
pub fn delay_of(
    path: Option<CallPath>,
    yours: Option<Duration>,
    theirs: Option<Duration>,
    buffer: Option<Duration>,
) -> Option<Duration> {
    let (yours, buffer) = (yours?, buffer?);
    match path {
        // The pair's round trip is yours; there's no second leg.
        Some(CallPath::Direct { .. }) => Some(yours / 2 + buffer),
        Some(CallPath::Relay) | None => Some(theirs? / 2 + yours / 2 + buffer),
    }
}

/// What this device holds of the delays in its call.
#[derive(Debug, Default)]
pub(crate) struct Delays {
    inner: Mutex<Held>,
}

#[derive(Debug, Default)]
struct Held {
    /// The room `theirs` is about.
    room: Option<ChannelId>,
    /// Others' round trips, from the last `voice.pings`.
    theirs: HashMap<UserId, Duration>,
    /// Each person's jitter buffer as last measured in this call: kept while they're
    /// silent, when there's nothing to measure.
    buffers: HashMap<UserId, Duration>,
    /// As last announced.
    shown: Option<VoiceDelays>,
}

impl Delays {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The server sent the latest round trips in `channel`: kept if that's the room of this
/// device's call and the call is up, in place of what was held. One that comes before
/// the call is up, or after it ended, is dropped: the next comes within seconds.
pub(crate) fn received_pings(sh: &Shared, channel: ChannelId, pings: Vec<VoicePingDto>) {
    let call_up = sh.calls.stats().is_some();
    if !call_up || sh.voice.here() != Some(channel) {
        tracing::debug!("round trips for a call this device isn't in; ignored");
        return;
    }
    {
        let mut held = sh.calls.delays.lock();
        held.room = Some(channel);
        held.theirs = pings
            .into_iter()
            .map(|p| {
                let rtt = Duration::from_millis(u64::from(p.rtt_ms.min(MAX_RTT_MS)));
                (p.user_id, rtt)
            })
            .collect();
    }
    refresh(sh);
}

/// The call was sampled: keep each person's jitter buffer, report your round trip if
/// that's due, and say if the delays changed.
pub(super) fn sampled(sh: &Arc<Shared>, reporter: &mut Reporter) {
    let stats = sh.calls.stats();
    if let Some(stats) = &stats {
        keep_buffers(sh, stats);
    }
    let connected = sh.calls.lock().state == CallState::Connected;
    let round_trip = stats.and_then(|s| s.round_trip).filter(|_| connected);
    let server_has = sh
        .server_voice_ping
        .load(std::sync::atomic::Ordering::Relaxed);
    if let Some(rtt_ms) = reporter.due(server_has, round_trip, Instant::now()) {
        reporter.send(sh.clone(), rtt_ms);
    }
    refresh(sh);
}

/// Keep each person's jitter buffer from `stats`; someone silent keeps their last.
fn keep_buffers(sh: &Shared, stats: &super::CallStats) {
    let mut held = sh.calls.delays.lock();
    for person in &stats.people {
        if let Some(buffer) = person.reception.jitter_buffer {
            held.buffers.insert(person.user, buffer);
        }
    }
}

/// The call ended: nothing is held, and there are no delays.
pub(super) fn ended(sh: &Shared) {
    {
        let mut held = sh.calls.delays.lock();
        let shown = held.shown.take();
        *held = Held {
            shown,
            ..Held::default()
        };
    }
    refresh(sh);
}

/// Work the delays out again from what is held, and say so if they changed. Who is in
/// the call comes from voice states, so someone who left drops out here at once, and
/// what was held of them goes: back again, they start without figures. Called when
/// something it reads changes: a sample, a `voice.pings`, voice states, the call
/// starting or ending.
pub(super) fn refresh(sh: &Shared) {
    let now = current(sh);
    let changed = {
        let mut held = sh.calls.delays.lock();
        let changed = held.shown != now;
        held.shown = now;
        changed
    };
    if changed {
        let _ = sh.events.send(ClientEvent::VoiceDelaysChanged);
    }
}

/// The delays now: `None` without a call up.
fn current(sh: &Shared) -> Option<VoiceDelays> {
    let stats = sh.calls.stats()?;
    let room = sh.voice.here()?;
    let others: Vec<UserId> = sh
        .voice
        .in_channel(room)
        .into_iter()
        .map(|s| s.user_id)
        .filter(|user| *user != sh.user.id)
        .collect();
    let mut held = sh.calls.delays.lock();
    held.theirs.retain(|user, _| others.contains(user));
    held.buffers.retain(|user, _| others.contains(user));
    let theirs_here = held.room == Some(room);
    let people = others
        .into_iter()
        .map(|user| {
            let theirs = held.theirs.get(&user).copied().filter(|_| theirs_here);
            let buffer = held.buffers.get(&user).copied();
            PersonDelay {
                user,
                delay: delay_of(stats.path, stats.round_trip, theirs, buffer),
                their_round_trip: theirs,
                jitter_buffer: buffer,
            }
        })
        .collect();
    Some(VoiceDelays {
        round_trip: stats.round_trip,
        path: stats.path,
        people,
    })
}

/// Reports your round trip to the server about every [`REPORT_EVERY`] while a call is
/// up: owned by the call, so a call that ends stops reporting (a report on its way is
/// dropped with it).
pub(super) struct Reporter {
    /// No report before this; `None`: as soon as there's a round trip.
    next: Option<Instant>,
    sending: Option<BoxFuture<'static, Reported>>,
    /// The server has no such route: not tried again in this call.
    off: bool,
}

/// How a report went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reported {
    Done,
    /// Too often: not again for this long.
    Wait(Duration),
    /// The server doesn't take them.
    Unsupported,
    /// Anything else (no seat here any more, the network): the next is tried as usual.
    Failed,
}

impl Reporter {
    pub(super) fn new() -> Self {
        Reporter {
            next: None,
            sending: None,
            off: false,
        }
    }

    /// After a sample at `now`: the round trip to report, in milliseconds, if a report
    /// is due. Only to a server that takes them, with a round trip measured, one at a
    /// time, and not before the last one's wait is up.
    pub(super) fn due(
        &mut self,
        server_has: bool,
        round_trip: Option<Duration>,
        now: Instant,
    ) -> Option<u32> {
        if self.off || !server_has || self.sending.is_some() {
            return None;
        }
        let round_trip = round_trip?;
        if self.next.is_some_and(|next| now < next) {
            return None;
        }
        self.next = Some(now + REPORT_EVERY);
        Some(millis(round_trip))
    }

    /// Start telling the server `rtt_ms`; [`Self::answered`] takes how it went.
    fn send(&mut self, sh: Arc<Shared>, rtt_ms: u32) {
        self.sending = Some(Box::pin(async move {
            reported(sh.api.voice_ping(&VoicePingRequest { rtt_ms }).await)
        }));
    }

    /// Resolves when a report on its way is answered. Cancel-safe.
    pub(super) async fn answer(&mut self) -> Reported {
        let Some(sending) = self.sending.as_mut() else {
            return std::future::pending().await;
        };
        let answer = sending.await;
        self.sending = None;
        answer
    }

    pub(super) fn answered(&mut self, answer: Reported, now: Instant) {
        match answer {
            Reported::Done | Reported::Failed => {}
            Reported::Wait(wait) => {
                let after = now + wait;
                self.next = Some(self.next.map_or(after, |next| next.max(after)));
            }
            Reported::Unsupported => self.off = true,
        }
    }

    #[cfg(test)]
    fn sending_for_test(&mut self) {
        self.sending = Some(Box::pin(async { Reported::Done }));
    }
}

/// Rounded to the nearest millisecond, at most [`MAX_RTT_MS`].
fn millis(d: Duration) -> u32 {
    let ms = (d.as_micros() + 500) / 1000;
    u32::try_from(ms).unwrap_or(u32::MAX).min(MAX_RTT_MS)
}

fn reported(said: Result<(), ApiError>) -> Reported {
    match said {
        Ok(()) => Reported::Done,
        Err(ApiError::Status {
            code: ErrorCode::RateLimited,
            retry_after_s,
            ..
        }) => Reported::Wait(Duration::from_secs(retry_after_s.unwrap_or(REPORT_EVERY_S))),
        Err(ApiError::Status {
            code: ErrorCode::UnknownEndpoint,
            ..
        }) => Reported::Unsupported,
        Err(e) => {
            tracing::debug!(error = %e, "couldn't report the round trip");
            Reported::Failed
        }
    }
}

impl ClientHandle {
    /// About how long each person's voice takes to reach you in your call, and your own
    /// round trip; `None` when no call is up. Others' delays need their apps to report
    /// (a server with [voice pings](Self::server_has_voice_pings)). Changes come with
    /// [`ClientEvent::VoiceDelaysChanged`], at most about once a second, and when
    /// someone's figures arrive.
    pub fn voice_delays(&self) -> Option<VoiceDelays> {
        self.shared.calls.delays.lock().shown.clone()
    }

    /// Whether the server passes round trips between people in a call
    /// (`voice.ping.v1`), as of the last connection; false until connected once.
    pub fn server_has_voice_pings(&self) -> bool {
        self.shared
            .server_voice_ping
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Hooks for testing what an app shows of the delays, without a call or a server.
#[cfg(feature = "testing")]
impl ClientHandle {
    /// Pretend this device's call in `channel` is up, with `seats` in it (yours among
    /// them; again with fewer: someone left) and `stats` as its latest sample. The
    /// delays follow as in a real call, announced the same way.
    pub fn pretend_call_up(
        &self,
        channel: ChannelId,
        seats: Vec<yapp_protocol::http::VoiceStateDto>,
        stats: super::CallStats,
    ) {
        let sh = &self.shared;
        sh.voice.replace(sh.user.id, seats);
        sh.voice.set_here(Some(channel));
        sh.calls.set_state(CallState::Connected);
        for event in [ClientEvent::VoiceChanged, ClientEvent::CallChanged] {
            let _ = sh.events.send(event);
        }
        self.pretend_call_sample(stats);
    }

    /// Pretend the call up ([`Self::pretend_call_up`]) was sampled again: what a real
    /// call does every second, with the same announcements (the stats, then the delays,
    /// each only if they changed).
    pub fn pretend_call_sample(&self, stats: super::CallStats) {
        let sh = &self.shared;
        keep_buffers(sh, &stats);
        if sh.calls.set_stats(Some(stats)) {
            let _ = sh.events.send(ClientEvent::CallStatsChanged);
        }
        refresh(sh);
    }

    /// Pretend the server sent the round trips in `channel` (`voice.pings`).
    pub fn pretend_voice_pings(&self, channel: ChannelId, pings: Vec<VoicePingDto>) {
        received_pings(&self.shared, channel, pings);
    }

    /// Pretend the server does, or doesn't, pass round trips (`voice.ping.v1`).
    pub fn pretend_server_has_voice_pings(&self, has: bool) {
        self.shared
            .server_voice_ping
            .store(has, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Option<Duration> {
        Some(Duration::from_millis(ms))
    }

    #[test]
    fn through_the_media_server_it_is_both_halves_and_the_buffer() {
        let relay = Some(CallPath::Relay);
        assert_eq!(delay_of(relay, ms(20), ms(60), ms(30)), ms(70));
        assert_eq!(
            delay_of(None, ms(20), ms(60), ms(30)),
            ms(70),
            "unknown: relay"
        );
        assert_eq!(
            delay_of(relay, ms(20), None, ms(30)),
            None,
            "theirs unknown"
        );
        assert_eq!(delay_of(relay, None, ms(60), ms(30)), None, "yours unknown");
        assert_eq!(delay_of(relay, ms(20), ms(60), None), None, "not heard yet");
    }

    #[test]
    fn direct_it_is_half_the_pairs_round_trip_and_the_buffer() {
        let direct = Some(CallPath::Direct { same_network: true });
        assert_eq!(delay_of(direct, ms(4), None, ms(20)), ms(22));
        assert_eq!(
            delay_of(direct, ms(4), ms(500), ms(20)),
            ms(22),
            "their figure to the media server doesn't count"
        );
    }

    #[test]
    fn the_first_report_goes_once_there_is_a_round_trip_then_every_five_seconds() {
        let mut r = Reporter::new();
        let t = Instant::now();
        let s = |secs: f64| t + Duration::from_secs_f64(secs);
        assert_eq!(r.due(true, None, s(1.0)), None, "nothing measured yet");
        assert_eq!(r.due(true, ms(42), s(2.0)), Some(42));
        assert_eq!(r.due(true, ms(43), s(3.0)), None);
        assert_eq!(r.due(true, ms(43), s(6.9)), None);
        assert_eq!(r.due(true, ms(44), s(7.0)), Some(44));
        assert_eq!(r.due(true, ms(45), s(12.5)), Some(45));
    }

    #[test]
    fn only_to_a_server_that_takes_them() {
        let mut r = Reporter::new();
        let t = Instant::now();
        assert_eq!(r.due(false, ms(42), t), None);
        assert_eq!(r.due(true, ms(42), t), Some(42));
        r.answered(Reported::Unsupported, t);
        let later = t + Duration::from_secs(60);
        assert_eq!(r.due(true, ms(42), later), None, "not again in this call");
    }

    #[test]
    fn one_at_a_time_and_a_limit_waits() {
        let mut r = Reporter::new();
        let t = Instant::now();
        r.sending_for_test();
        assert_eq!(r.due(true, ms(42), t), None, "the last is still on its way");
        r.sending = None;
        assert_eq!(r.due(true, ms(42), t), Some(42));
        r.answered(Reported::Wait(Duration::from_secs(30)), t);
        let s = |secs| t + Duration::from_secs(secs);
        assert_eq!(r.due(true, ms(42), s(10)), None, "the server said 30 s");
        assert_eq!(r.due(true, ms(42), s(30)), Some(42));
        r.answered(Reported::Failed, s(30));
        assert_eq!(
            r.due(true, ms(42), s(35)),
            Some(42),
            "a failure keeps the pace"
        );
    }

    #[test]
    fn a_round_trip_goes_as_whole_milliseconds_within_range() {
        assert_eq!(millis(Duration::from_micros(400)), 0);
        assert_eq!(millis(Duration::from_micros(12_500)), 13);
        assert_eq!(millis(Duration::from_secs(9)), MAX_RTT_MS);
    }
}
