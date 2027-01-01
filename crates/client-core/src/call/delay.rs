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

use super::{BoxFuture, CallQuality, CallState, HeardConnection};
use crate::api::ApiError;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// How often your own round trip is reported while a call is up.
const REPORT_EVERY: Duration = Duration::from_secs(REPORT_EVERY_S);

/// How long someone's jitter buffer still says something after it was last measured.
const BUFFER_LASTS: Duration = Duration::from_secs(10);

/// The media server's word on someone comes this long after they were gone, at most, and
/// it was about that: it's bad once they're heard again, and gets better in steps of five
/// seconds. 23 at most were measured (LiveKit 1.14).
const LATE_WORD: Duration = Duration::from_secs(30);

/// Which way a call's audio goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPath {
    /// Through the media server (the SFU), as every group call does.
    Relay,
    /// Device to device; `same_network` when the connection's addresses are both the devices'
    /// own. That's one local network, or a VPN between two homes: so nobody is told that
    /// they're on the same network.
    Direct { same_network: bool },
}

/// A part of how long someone's voice takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayPart {
    TheirConnection,
    YourConnection,
    Buffer,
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
    /// How long their audio waits in this device's jitter buffer, as measured in the
    /// last seconds; `None` once they've been silent for a while.
    pub jitter_buffer: Option<Duration>,
    /// What at least half of a delay that isn't good is, once two reports of theirs in a row
    /// say so: your round trip is a second old and theirs up to seven, so a moment's trouble
    /// at the media server looks like theirs at first.
    pub mostly: Option<DelayPart>,
    /// Nothing of their voice comes any more, though it should: their connection is gone.
    pub cut_off: bool,
    /// How good their connection is, whatever the delay: the media server's word, or in a
    /// direct call, where it knows nothing of how they're heard, what comes of their voice
    /// here. `None` while nobody can tell.
    pub connection: Option<CallQuality>,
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

/// The part that is at least half of a delay with these parts, if one alone is and the
/// delay isn't good: a short one is nobody's fault, and mustn't count as if. In a direct
/// call there's one way between you two, and no telling whose side of it is slow.
fn largest_part(
    path: Option<CallPath>,
    yours: Option<Duration>,
    theirs: Option<Duration>,
    buffer: Option<Duration>,
) -> Option<DelayPart> {
    let total = delay_of(path, yours, theirs, buffer)
        .filter(|total| CallQuality::of_delay(*total) != CallQuality::Good)?;
    let direct = matches!(path, Some(CallPath::Direct { .. }));
    let sides = [
        (DelayPart::TheirConnection, theirs),
        (DelayPart::YourConnection, yours),
    ];
    let sides = sides.map(|(part, trip)| (part, trip.filter(|_| !direct).unwrap_or_default() / 2));
    let mut large = (sides.into_iter())
        .chain([(DelayPart::Buffer, buffer?)])
        .filter(|(_, takes)| !takes.is_zero() && *takes * 2 >= total);
    match (large.next(), large.next()) {
        (Some((part, _)), None) => Some(part),
        _ => None,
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
    theirs: HashMap<UserId, Theirs>,
    /// Each person's jitter buffer as last measured in this call, and when: kept a while
    /// ([`BUFFER_LASTS`]) when they're silent and there's nothing to measure.
    buffers: HashMap<UserId, (Duration, Instant)>,
    /// How others' connections are, by the media server's last word.
    connections: HashMap<UserId, CallQuality>,
    /// What the last sample had of their voices.
    seen: HashMap<UserId, Seen>,
    /// When people were last gone, if only for a second or two.
    unheard: HashMap<UserId, Instant>,
    /// As last announced.
    shown: Option<VoiceDelays>,
}

/// Someone's round trip as their app last reported it.
#[derive(Debug, Clone, Copy)]
struct Theirs {
    round_trip: Duration,
    /// The largest part of their delay, and how many reports in a row said so.
    largest: Option<DelayPart>,
    reports: u8,
}

/// What a sample had of someone's voice.
#[derive(Debug, Clone, Copy)]
struct Seen {
    cut_off: bool,
    quality: Option<CallQuality>,
}

/// Your own side of the delays: what a sample measured.
#[derive(Debug, Clone, Copy)]
struct Yours {
    path: Option<CallPath>,
    round_trip: Option<Duration>,
}

impl Yours {
    fn of(stats: &super::CallStats) -> Self {
        Yours {
            path: stats.path,
            round_trip: stats.round_trip,
        }
    }
}

impl Held {
    /// The call was sampled: each person's jitter buffer is kept, a silent one's last a while,
    /// and how their voices come.
    fn measured(&mut self, stats: &super::CallStats, now: Instant) {
        self.seen.clear();
        for person in &stats.people {
            if let Some(buffer) = person.reception.jitter_buffer {
                self.buffers.insert(person.user, (buffer, now));
            }
            // One who was bad already isn't for having been gone.
            let word = self.connection(person.user, None, now);
            let was_good = word.is_none_or(|word| word == CallQuality::Good);
            if person.cut_off || (person.missed && was_good) {
                self.unheard.insert(person.user, now);
            }
            let seen = Seen {
                cut_off: person.cut_off,
                quality: person.reception.quality(),
            };
            self.seen.insert(person.user, seen);
        }
    }

    /// Who left takes along what was held of them.
    fn keep(&mut self, here: &[UserId]) {
        self.theirs.retain(|user, _| here.contains(user));
        self.buffers.retain(|user, _| here.contains(user));
        self.connections.retain(|user, _| here.contains(user));
        self.unheard.retain(|user, _| here.contains(user));
    }

    /// How good `user`'s connection is, over `path`.
    fn connection(
        &self,
        user: UserId,
        path: Option<CallPath>,
        now: Instant,
    ) -> Option<CallQuality> {
        if matches!(path, Some(CallPath::Direct { .. })) {
            return self.seen.get(&user)?.quality;
        }
        let late = |at: &Instant| now.saturating_duration_since(*at) < LATE_WORD;
        let late = self.unheard.get(&user).is_some_and(late);
        (self.connections.get(&user).copied()).filter(|_| !late)
    }

    fn buffer(&self, user: UserId, now: Instant) -> Option<Duration> {
        let (buffer, at) = self.buffers.get(&user)?;
        (now.saturating_duration_since(*at) < BUFFER_LASTS).then_some(*buffer)
    }

    /// The round trips of a `voice.pings`, in place of what was held. It has everyone's,
    /// also of those who didn't report since the last: the same figure isn't a new report.
    fn reported(&mut self, pings: Vec<VoicePingDto>, yours: Yours, now: Instant) {
        let before = std::mem::take(&mut self.theirs);
        for ping in pings {
            let user = ping.user_id;
            let round_trip = Duration::from_millis(u64::from(ping.rtt_ms.min(MAX_RTT_MS)));
            let was = before.get(&user).copied();
            let buffer = self.buffer(user, now);
            let theirs = was
                .filter(|w| w.round_trip == round_trip)
                .unwrap_or_else(|| {
                    let largest =
                        largest_part(yours.path, yours.round_trip, Some(round_trip), buffer);
                    let again = was.filter(|w| w.largest == largest);
                    Theirs {
                        round_trip,
                        largest,
                        reports: again.map_or(0, |w| w.reports).saturating_add(1),
                    }
                });
            self.theirs.insert(user, theirs);
        }
    }

    /// `user`'s delay as it is `now`. A largest part that isn't the one their reports said
    /// starts counting anew.
    fn person(&mut self, user: UserId, yours: Yours, now: Instant) -> PersonDelay {
        let buffer = self.buffer(user, now);
        let theirs = self.theirs.get_mut(&user);
        let round_trip = theirs.as_ref().map(|t| t.round_trip);
        let largest = largest_part(yours.path, yours.round_trip, round_trip, buffer);
        let mostly = theirs.and_then(|theirs| {
            if theirs.largest != largest {
                (theirs.largest, theirs.reports) = (largest, 0);
            }
            largest.filter(|_| theirs.reports >= 2)
        });
        PersonDelay {
            user,
            delay: delay_of(yours.path, yours.round_trip, round_trip, buffer),
            their_round_trip: round_trip,
            jitter_buffer: buffer,
            mostly,
            cut_off: self.seen.get(&user).is_some_and(|seen| seen.cut_off),
            connection: self.connection(user, yours.path, now),
        }
    }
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
    let stats = sh.calls.stats();
    let Some(stats) = stats.filter(|_| sh.voice.here() == Some(channel)) else {
        tracing::debug!("round trips for a call this device isn't in; ignored");
        return;
    };
    {
        let mut held = sh.calls.delays.lock();
        if held.room.replace(channel) != Some(channel) {
            held.theirs.clear();
        }
        held.reported(pings, Yours::of(&stats), Instant::now());
    }
    refresh(sh);
}

/// The call was sampled: keep each person's jitter buffer, report your round trip if
/// that's due, and say if the delays changed.
pub(super) fn sampled(sh: &Arc<Shared>, reporter: &mut Reporter) {
    let stats = sh.calls.stats();
    if let Some(stats) = &stats {
        sh.calls.delays.lock().measured(stats, Instant::now());
    }
    let connected = sh.calls.lock().state == CallState::Connected;
    let round_trip = stats
        .and_then(|s| s.server_round_trip)
        .filter(|_| connected);
    let server_has = sh
        .server_voice_ping
        .load(std::sync::atomic::Ordering::Relaxed);
    if let Some(rtt_ms) = reporter.due(server_has, round_trip, Instant::now()) {
        reporter.send(sh.clone(), rtt_ms);
    }
    refresh(sh);
}

/// The media server said how others' connections are.
pub(super) fn connections(sh: &Shared, theirs: Vec<HeardConnection>) {
    let theirs = theirs.into_iter();
    let ours = theirs.filter_map(|one| Some((one.identity.parse().ok()?, one.quality)));
    sh.calls.delays.lock().connections = ours.collect();
    refresh(sh);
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
    // Without our server nobody's seat is known, and they may all be there still.
    if sh.voice.seats_known() {
        held.keep(&others);
    }
    if held.room != Some(room) {
        held.theirs.clear();
    }
    let (yours, now) = (Yours::of(&stats), Instant::now());
    let people = (others.into_iter())
        .map(|user| held.person(user, yours, now))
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
    /// Pretend the call you're in ([`Self::pretend_in_call`]) was sampled: what a real call
    /// does every second, with the same announcements (the stats, then the delays, each only
    /// if they changed).
    pub fn pretend_call_sample(&self, stats: super::CallStats) {
        let sh = &self.shared;
        sh.calls.delays.lock().measured(&stats, Instant::now());
        if sh.calls.set_stats(Some(stats)) {
            let _ = sh.events.send(ClientEvent::CallStatsChanged);
        }
        refresh(sh);
    }

    /// Pretend the media server said how others' connections are.
    pub fn pretend_connections(&self, theirs: Vec<HeardConnection>) {
        connections(&self.shared, theirs);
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
    use super::super::{CallStats, PersonStats, Reception};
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

    /// What's said of someone after each of their reports in turn, yours being `yours`.
    fn said(yours: u64, buffer: u64, reports: &[u32]) -> Vec<Option<DelayPart>> {
        let (mut held, user, now) = (Held::default(), UserId::new(), Instant::now());
        held.buffers
            .insert(user, (Duration::from_millis(buffer), now));
        let yours = Yours {
            path: Some(CallPath::Relay),
            round_trip: ms(yours),
        };
        let said = reports.iter().map(|rtt_ms| {
            let ping = VoicePingDto {
                user_id: user,
                rtt_ms: *rtt_ms,
            };
            held.reported(vec![ping], yours, now);
            // Samples come between the reports.
            held.person(user, yours, now);
            held.person(user, yours, now).mostly
        });
        said.collect()
    }

    #[test]
    fn a_side_is_named_only_when_two_reports_in_a_row_say_its_half() {
        use DelayPart::*;
        let theirs = Some(TheirConnection);
        assert_eq!(said(12, 16, &[900, 910]), [None, theirs]);
        assert_eq!(said(12, 16, &[100, 900, 100]), [None; 3], "a hiccup");
        assert_eq!(said(12, 16, &[900, 100, 900]), [None; 3], "two of them");
        // The server passes on the last one again as somebody else reports.
        assert_eq!(said(12, 16, &[900, 900, 900]), [None; 3], "one report");
        assert_eq!(said(900, 16, &[40, 41])[1], Some(YourConnection));
        assert_eq!(said(12, 400, &[40, 41])[1], Some(Buffer));
        // The largest, but not half; and two that share it evenly.
        assert_eq!(said(400, 180, &[420, 421])[1], None);
        assert_eq!(said(400, 0, &[401, 400])[1], None);
    }

    #[test]
    fn what_your_own_figure_changes_in_between_starts_over() {
        let (mut held, user, now) = (Held::default(), UserId::new(), Instant::now());
        held.buffers.insert(user, (Duration::from_millis(16), now));
        let yours = |rtt| Yours {
            path: Some(CallPath::Relay),
            round_trip: ms(rtt),
        };
        let report = |held: &mut Held, rtt_ms| {
            let user_id = user;
            held.reported(vec![VoicePingDto { user_id, rtt_ms }], yours(12), now);
        };
        report(&mut held, 900);
        // The media server had a hiccup: yours was slow too, a second later.
        assert_eq!(held.person(user, yours(900), now).mostly, None);
        report(&mut held, 910);
        assert_eq!(held.person(user, yours(12), now).mostly, None);
        report(&mut held, 905);
        let theirs = Some(DelayPart::TheirConnection);
        assert_eq!(held.person(user, yours(12), now).mostly, theirs);
    }

    #[test]
    fn a_direct_call_names_no_side() {
        let direct = Some(CallPath::Direct { same_network: true });
        assert_eq!(largest_part(direct, ms(900), ms(900), ms(16)), None);
        let buffer = Some(DelayPart::Buffer);
        assert_eq!(largest_part(direct, ms(12), None, ms(400)), buffer);
    }

    /// Whether `user` is cut off, and how their connection is, once `stats` came in.
    fn connection(
        held: &mut Held,
        user: UserId,
        stats: &CallStats,
        now: Instant,
    ) -> (bool, Option<CallQuality>) {
        held.measured(stats, now);
        let person = held.person(user, Yours::of(stats), now);
        (person.cut_off, person.connection)
    }

    /// `user` in a call, by `path`, with so much of their voice `lost`.
    fn heard(user: UserId, path: CallPath, cut_off: bool, lost: Option<f32>) -> CallStats {
        CallStats {
            path: Some(path),
            people: vec![PersonStats {
                user,
                cut_off,
                missed: false,
                reception: Reception {
                    loss: lost,
                    ..Reception::default()
                },
            }],
            ..CallStats::default()
        }
    }

    /// Its word on someone who was gone for ten seconds comes after thirteen, and is good again
    /// only twenty later (measured with LiveKit 1.14).
    #[test]
    fn the_media_servers_late_word_on_someone_who_was_cut_off_doesnt_count() {
        let (mut held, user, start) = (Held::default(), UserId::new(), Instant::now());
        let mut after = |secs: u64, cut_off, says| {
            held.connections.insert(user, says);
            let stats = heard(user, CallPath::Relay, cut_off, None);
            let now = start + Duration::from_secs(secs);
            connection(&mut held, user, &stats, now)
        };
        use CallQuality::{Fair, Good, Poor};
        assert_eq!(after(0, false, Fair), (false, Some(Fair)));
        assert_eq!(after(10, true, Good), (true, None));
        assert_eq!(after(13, false, Poor), (false, None));
        assert_eq!(after(39, false, Fair), (false, None));
        assert_eq!(after(40, false, Fair), (false, Some(Fair)));
    }

    /// Gone for two seconds, someone had LiveKit's "poor" eight later. But its word on someone
    /// it was bad with already stays.
    #[test]
    fn nor_does_it_after_a_second_without_them_unless_it_was_bad_before() {
        let start = Instant::now();
        let after = |before| {
            let (mut held, user) = (Held::default(), UserId::new());
            held.connections.insert(user, before);
            let mut stats = heard(user, CallPath::Relay, false, None);
            stats.people[0].missed = true;
            connection(&mut held, user, &stats, start);
            held.connections.insert(user, CallQuality::Poor);
            stats.people[0].missed = false;
            let now = start + Duration::from_secs(8);
            connection(&mut held, user, &stats, now)
        };
        assert_eq!(after(CallQuality::Good), (false, None));
        assert_eq!(after(CallQuality::Fair), (false, Some(CallQuality::Poor)));
    }

    #[test]
    fn heard_directly_it_is_what_comes_of_their_voice_that_counts() {
        let (mut held, user, now) = (Held::default(), UserId::new(), Instant::now());
        held.connections.insert(user, CallQuality::Poor);
        let direct = CallPath::Direct { same_network: true };
        let mut lost = |lost| connection(&mut held, user, &heard(user, direct, false, lost), now).1;
        assert_eq!(lost(Some(0.0)), Some(CallQuality::Good));
        assert_eq!(lost(Some(0.03)), Some(CallQuality::Fair));
        assert_eq!(lost(Some(0.2)), Some(CallQuality::Poor));
        assert_eq!(lost(None), None, "nothing came to tell by");
        // Your own connection loses the others' voices too: that's not theirs.
        let relayed = heard(user, CallPath::Relay, false, Some(0.2));
        held.connections.clear();
        assert_eq!(connection(&mut held, user, &relayed, now).1, None);
    }

    #[test]
    fn who_is_silent_for_ten_seconds_has_no_delay() {
        let (mut held, user, start) = (Held::default(), UserId::new(), Instant::now());
        held.buffers
            .insert(user, (Duration::from_millis(16), start));
        let yours = Yours {
            path: Some(CallPath::Relay),
            round_trip: ms(12),
        };
        let ping = VoicePingDto {
            user_id: user,
            rtt_ms: 100,
        };
        held.reported(vec![ping], yours, start);
        let mut after = |secs| {
            let now = start + Duration::from_secs(secs);
            held.person(user, yours, now).delay
        };
        assert_eq!(after(9), ms(72));
        assert_eq!(after(10), None);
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
