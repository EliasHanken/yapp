//! Makes the call follow the seat: connected while this device holds a seat, to that
//! seat's room, sending and hearing as your mute, deafen and push-to-talk say, on the
//! microphone and speakers you picked (or the stand-ins while they're gone).
//!
//! One task per client, started with it when the app gave a [`CallEngine`]. It wakes
//! when voice state or your device pick changes, when the call reports something, when
//! a retry is due, or when the call is due to be sampled ([`stats`]).

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};

use super::speaking::Speaking;
use super::{
    BoxFuture, Call, CallControls, CallEngine, CallError, CallEvent, CallEvents, CallState,
    DeviceKind, DeviceSelection, HeardSpeaker, MediaPass, Speaker, devices, noise, stats,
};
use crate::client::ClientEvent;
use crate::engine::Shared;
use crate::voice;

/// Connecting takes a few round trips; past this the media server isn't answering.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Waits between attempts to connect, doubling up to the cap, with jitter so that a
/// room full of people dropped at once don't all come back in the same instant.
const RETRY_FIRST: Duration = Duration::from_millis(500);
const RETRY_CAP: Duration = Duration::from_secs(15);
/// Without a media service the answer won't change soon: ask again rarely.
const UNAVAILABLE_RETRY: Duration = Duration::from_secs(30);
/// Hanging up tells the media server we've gone; on a dead network that never finishes.
/// Past this we stop waiting (the media server notices by itself), so leaving, moving
/// and shutting down never hang on it.
const HANG_UP_TIMEOUT: Duration = Duration::from_secs(2);
/// Switching devices stops and restarts the sound card; past this something is stuck,
/// and we stop waiting (the engine keeps the microphone as the controls say, however
/// late the switch ends).
const SWITCH_TIMEOUT: Duration = Duration::from_secs(2);

/// A call that is up, and what it was last told.
struct Live {
    room: ChannelId,
    call: Box<dyn Call>,
    events: mpsc::UnboundedReceiver<CallEvent>,
    controls: CallControls,
    /// The devices it was last asked to use, whether or not that worked: one that
    /// failed isn't asked for again until what it should use changes.
    asked: DeviceSelection,
    /// A device switch under way. One at a time; mute and the like don't wait for it.
    switching: Option<Switching>,
    /// Samples how the call is doing; goes with it.
    sampler: stats::Sampler,
    /// Who shows as speaking in it.
    speaking: Speaking,
}

struct Switching {
    kind: DeviceKind,
    /// Done, with why not if it didn't work.
    done: BoxFuture<'static, Result<(), String>>,
}

/// What a call that is up did next.
enum FromCall {
    Event(Option<CallEvent>),
    Switched(DeviceKind, Result<(), String>),
    Sample(stats::Sampling),
    /// Someone who stopped speaking has shown long enough.
    HoldOver,
}

/// Why no call came up this time.
enum NoCall {
    /// Nothing to connect with now (no media service, or none this engine speaks).
    Unavailable,
    /// The seat moved while we fetched the pass.
    Moved,
    /// A join from this device is on its way, with a pass: its answer wakes us.
    Joining,
    /// The microphone or speakers wouldn't open: waits for you to act.
    NoDevices,
    /// Worth trying again soon.
    Failed,
}

pub(crate) async fn run(sh: Arc<Shared>, engine: Arc<dyn CallEngine>) {
    let mut driver = Driver {
        wake: sh.events.subscribe(),
        sh,
        engine,
        live: None,
        wanted: None,
        retry: Retry::default(),
    };
    loop {
        if driver.follow_seat().await == Next::Stop {
            break;
        }
        if driver.wait().await == Next::Stop {
            break;
        }
    }
    hang_up(&driver.sh, driver.live.take()).await;
}

struct Driver {
    sh: Arc<Shared>,
    engine: Arc<dyn CallEngine>,
    wake: broadcast::Receiver<ClientEvent>,
    live: Option<Live>,
    /// The room last wanted; a new one starts the attempts afresh.
    wanted: Option<ChannelId>,
    retry: Retry,
}

#[derive(PartialEq, Eq)]
enum Next {
    Continue,
    /// The client is shutting down.
    Stop,
}

impl Driver {
    /// Bring the call in line with the seat and the controls: hang up, connect or
    /// apply, as needed.
    async fn follow_seat(&mut self) -> Next {
        let sh = &self.sh;
        loop {
            let want = sh.voice.here();
            if want != self.wanted {
                self.wanted = want;
                self.retry.reset();
            }
            if self.live.as_ref().is_some_and(|l| Some(l.room) != want) {
                hang_up(sh, self.live.take()).await;
                self.retry.reset();
            }
            match (self.live.as_mut(), want) {
                (Some(live), Some(_)) => {
                    let controls = controls(sh);
                    if controls != live.controls {
                        live.call.apply(controls);
                        live.controls = controls;
                    }
                    hush(sh, live);
                    if live.switching.is_none() {
                        start_switch(live, devices::selection(sh));
                    }
                }
                (None, Some(room)) if self.retry.due() => {
                    let state = if self.retry.attempts > 0 {
                        CallState::Reconnecting
                    } else {
                        CallState::Connecting
                    };
                    set_state(sh, state);
                    // Leaving or moving while connecting gives the connect up (dropping
                    // it closes what it opened); mute and the like are applied once it's
                    // up, below.
                    let attempt = tokio::select! {
                        _ = sh.cancel.cancelled() => return Next::Stop,
                        () = seat_leaves(&mut self.wake, sh, room) => continue,
                        attempt = connect(sh, self.engine.as_ref(), room) => attempt,
                    };
                    match attempt {
                        Ok(live) => {
                            self.live = Some(live);
                            self.retry.reset();
                            set_state(sh, CallState::Connected);
                            stats::began(sh);
                        }
                        // The frame saying where the seat went is on its way; it wakes us.
                        Err(NoCall::Moved) => self.retry.back_off(),
                        Err(NoCall::Joining) => return Next::Continue,
                        Err(NoCall::Unavailable) => {
                            set_state(sh, CallState::Unavailable);
                            self.retry.wait(UNAVAILABLE_RETRY);
                        }
                        Err(NoCall::NoDevices) => {
                            set_state(sh, CallState::NoDevices);
                            self.retry.hold();
                        }
                        Err(NoCall::Failed) => {
                            set_state(sh, CallState::Reconnecting);
                            self.retry.back_off();
                        }
                    }
                    // Look again: the seat or the controls may have changed meanwhile.
                    continue;
                }
                (None, None) => {
                    self.retry.reset();
                    set_state(sh, CallState::Idle);
                }
                // A retry is due later; or a call without a seat, hung up above.
                (None, Some(_)) | (Some(_), None) => {}
            }
            return Next::Continue;
        }
    }

    /// Wait until voice state changes, the call reports something, or a retry is due.
    async fn wait(&mut self) -> Next {
        loop {
            tokio::select! {
                _ = self.sh.cancel.cancelled() => return Next::Stop,
                woke = self.wake.recv() => match woke {
                    Ok(
                        ClientEvent::VoiceChanged
                        | ClientEvent::Connection(_)
                        | ClientEvent::AudioDevicesChanged
                        | ClientEvent::NoiseSuppressionChanged,
                    )
                    | Err(broadcast::error::RecvError::Lagged(_)) => return Next::Continue,
                    // Messages and the like: nothing for the call.
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => return Next::Stop,
                },
                from_call = from_call(self.live.as_mut()) => {
                    let event = match from_call {
                        FromCall::Event(event) => event,
                        FromCall::Sample(stats::Sampling::Due) => {
                            if let Some(live) = self.live.as_mut() {
                                live.sampler.start(live.call.as_ref());
                            }
                            continue;
                        }
                        FromCall::Sample(stats::Sampling::Done(sample)) => {
                            stats::sampled(&self.sh, sample);
                            continue;
                        }
                        FromCall::HoldOver => {
                            if let Some(live) = self.live.as_mut() {
                                live.speaking.expire(Instant::now());
                                set_speakers(&self.sh, live.speaking.shown());
                            }
                            continue;
                        }
                        FromCall::Switched(kind, result) => {
                            if let Some(live) = self.live.as_mut() {
                                live.switching = None;
                            }
                            switch_failed(&self.sh, kind, result.err());
                            // Maybe the other kind of device is next.
                            return Next::Continue;
                        }
                    };
                    match event {
                        Some(CallEvent::Speakers(heard)) => {
                            if let Some(live) = self.live.as_mut() {
                                let others = others(&self.sh, &heard);
                                live.speaking.others(others, Instant::now());
                                set_speakers(&self.sh, live.speaking.shown());
                            }
                        }
                        Some(CallEvent::YouSpeaking(level)) => {
                            if let Some(live) = self.live.as_mut() {
                                // Muted, you never show, whatever the engine says.
                                let you = level.filter(|_| live.controls.send).map(|level| {
                                    Speaker {
                                        user: self.sh.user.id,
                                        level,
                                    }
                                });
                                live.speaking.you(you, Instant::now());
                                set_speakers(&self.sh, live.speaking.shown());
                            }
                        }
                        Some(CallEvent::DevicesChanged(lists)) => devices::listed(&self.sh, lists),
                        Some(CallEvent::NoiseSuppression(active)) => {
                            noise::set_active(&self.sh, Some(active));
                        }
                        Some(CallEvent::Reconnecting) => {
                            set_state(&self.sh, CallState::Reconnecting);
                        }
                        Some(CallEvent::Reconnected) => set_state(&self.sh, CallState::Connected),
                        Some(CallEvent::Ended(why)) => {
                            tracing::info!(?why, "the call ended; connecting again if still seated");
                            self.call_ended().await;
                        }
                        // The engine dropped its sender without saying why: the same.
                        None => self.call_ended().await,
                    }
                    return Next::Continue;
                }
                _ = self.retry.sleep() => return Next::Continue,
                () = self.sh.calls.retry_wanted() => {
                    self.retry.reset();
                    return Next::Continue;
                }
            }
        }
    }

    /// The engine ended the call: forget it, and come back soon if still seated here.
    async fn call_ended(&mut self) {
        hang_up(&self.sh, self.live.take()).await;
        set_state(&self.sh, CallState::Reconnecting);
        self.retry.back_off();
    }
}

/// Fetch a pass for `room` and connect with it.
async fn connect(sh: &Shared, engine: &dyn CallEngine, room: ChannelId) -> Result<Live, NoCall> {
    if sh.voice.joining() == Some(room) {
        return Err(NoCall::Joining);
    }
    let pass = match voice::media_grant(sh).await {
        Ok(Some(pass)) => pass,
        // No seat here any more (the frame saying so is on its way), or no media service.
        Ok(None) if sh.voice.here() != Some(room) => return Err(NoCall::Moved),
        Ok(None) => return Err(NoCall::Unavailable),
        Err(e) => {
            tracing::warn!(error = %e, "couldn't get a pass into the voice room");
            return Err(NoCall::Failed);
        }
    };
    if pass.room != room.to_string() {
        return Err(NoCall::Moved);
    }
    if pass.engine != engine.kind() {
        tracing::warn!(engine = ?pass.engine, "the server's media service isn't one this app speaks");
        return Err(NoCall::Unavailable);
    }
    // A fresh list, so that a pick unplugged since isn't asked for.
    devices::refresh(sh, engine).await;
    let devices = devices::selection(sh);
    let controls = controls(sh);
    let (events, receiver) = CallEvents::channel();
    let pass = MediaPass {
        url: pass.url,
        token: pass.token,
    };
    let connecting = engine.connect(pass, controls, devices.clone(), events);
    match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
        Ok(Ok(super::Connected {
            call,
            input,
            output,
        })) => {
            switch_failed(sh, DeviceKind::Input, input.err().map(|e| e.to_string()));
            switch_failed(sh, DeviceKind::Output, output.err().map(|e| e.to_string()));
            Ok(Live {
                room,
                call,
                events: receiver,
                controls,
                asked: devices,
                switching: None,
                sampler: stats::Sampler::new(),
                speaking: Speaking::default(),
            })
        }
        Ok(Err(e @ CallError::Devices(_))) => {
            tracing::warn!(error = %e, "couldn't open the microphone or speakers");
            Err(NoCall::NoDevices)
        }
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "couldn't connect the call");
            Err(NoCall::Failed)
        }
        Err(_) => {
            tracing::warn!("connecting the call timed out");
            Err(NoCall::Failed)
        }
    }
}

/// Start moving `live` to `wanted`, one kind of device at a time.
fn start_switch(live: &mut Live, wanted: DeviceSelection) {
    for kind in [DeviceKind::Input, DeviceKind::Output] {
        let device = wanted.of(kind);
        if device == live.asked.of(kind) {
            continue;
        }
        let switching = live.call.use_device(kind, device.cloned());
        live.asked.set(kind, device.cloned());
        let done = async move {
            match tokio::time::timeout(SWITCH_TIMEOUT, switching).await {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(_) => Err("switching took too long; the device may still change".into()),
            }
        };
        live.switching = Some(Switching {
            kind,
            done: Box::pin(done),
        });
        return;
    }
}

/// Note why a switch of `kind` didn't work (`None`: it did), and say so if that's news.
fn switch_failed(sh: &Shared, kind: DeviceKind, why: Option<String>) {
    if let Some(why) = &why {
        tracing::warn!(?kind, why, "couldn't switch the call's device");
    }
    if sh.calls.set_switch_failed(kind, why) {
        let _ = sh.events.send(ClientEvent::AudioDevicesChanged);
    }
}

async fn hang_up(sh: &Shared, live: Option<Live>) {
    if let Some(live) = live
        && tokio::time::timeout(HANG_UP_TIMEOUT, live.call.hang_up())
            .await
            .is_err()
    {
        tracing::warn!("hanging up took too long; left to the media server");
    }
    set_speakers(sh, Vec::new());
    noise::set_active(sh, None);
    stats::ended(sh);
    for kind in [DeviceKind::Input, DeviceKind::Output] {
        switch_failed(sh, kind, None);
    }
}

/// Returns once the seat is no longer in `room` on this device.
async fn seat_leaves(wake: &mut broadcast::Receiver<ClientEvent>, sh: &Shared, room: ChannelId) {
    loop {
        match wake.recv().await {
            Ok(ClientEvent::VoiceChanged | ClientEvent::Connection(_))
            | Err(broadcast::error::RecvError::Lagged(_)) => {
                if sh.voice.here() != Some(room) {
                    return;
                }
            }
            Ok(_) => {}
            // Shutting down: the cancel token says so.
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

async fn from_call(live: Option<&mut Live>) -> FromCall {
    let Some(Live {
        events,
        switching,
        sampler,
        speaking,
        ..
    }) = live
    else {
        return std::future::pending().await;
    };
    let switched = async {
        match switching {
            Some(switching) => {
                let result = (&mut switching.done).await;
                FromCall::Switched(switching.kind, result)
            }
            None => std::future::pending().await,
        }
    };
    let hold_over = async {
        match speaking.next_expiry() {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        event = events.recv() => FromCall::Event(event),
        switched = switched => switched,
        sampling = sampler.next() => FromCall::Sample(sampling),
        () = hold_over => FromCall::HoldOver,
    }
}

fn controls(sh: &Shared) -> CallControls {
    CallControls {
        send: voice::mic_open_now(sh),
        deafened: sh.voice.choice().self_deaf,
        noise_suppression: noise::chosen(sh),
    }
}

fn set_state(sh: &Shared, state: CallState) {
    if sh.calls.set_state(state) {
        let _ = sh.events.send(ClientEvent::CallChanged);
    }
}

/// The others in `heard`. Our rooms name people by user id; anyone else isn't someone we
/// can show. You come from [`CallEvent::YouSpeaking`] only, and someone muted is quiet
/// whatever is heard of them (audio still on its way).
fn others(sh: &Shared, heard: &[HeardSpeaker]) -> Vec<Speaker> {
    heard
        .iter()
        .filter_map(|h| {
            let user = h.identity.parse::<UserId>().ok()?;
            (user != sh.user.id && !muted(sh, user)).then_some(Speaker {
                user,
                level: h.level,
            })
        })
        .collect()
}

/// Whether `user` muted themselves (deafened is muted too), as their voice state says.
fn muted(sh: &Shared, user: UserId) -> bool {
    sh.voice
        .of(user)
        .is_some_and(|state| state.self_mute || state.self_deaf)
}

/// Whoever is muted now goes dark at once, without the hold: you when not sending
/// (muted, or push-to-talk let go), others by their voice state.
fn hush(sh: &Shared, live: &mut Live) {
    let quiet: Vec<UserId> = live
        .speaking
        .shown()
        .iter()
        .map(|s| s.user)
        .filter(|&user| {
            if user == sh.user.id {
                !live.controls.send
            } else {
                muted(sh, user)
            }
        })
        .collect();
    if quiet.is_empty() {
        return;
    }
    for user in quiet {
        live.speaking.silence(user);
    }
    set_speakers(sh, live.speaking.shown());
}

fn set_speakers(sh: &Shared, speakers: Vec<Speaker>) {
    if sh.calls.set_speakers(speakers) {
        let _ = sh.events.send(ClientEvent::SpeakingChanged);
    }
}

/// When to try connecting again.
#[derive(Default)]
struct Retry {
    at: Option<Instant>,
    /// Failed attempts in a row.
    attempts: u32,
    /// Not until asked (a new room, or [`crate::ClientHandle::retry_call`]).
    held: bool,
}

impl Retry {
    fn due(&self) -> bool {
        !self.held && self.at.is_none_or(|at| at <= Instant::now())
    }

    fn hold(&mut self) {
        self.attempts += 1;
        self.at = None;
        self.held = true;
    }

    fn reset(&mut self) {
        *self = Retry::default();
    }

    fn back_off(&mut self) {
        let doubled = RETRY_FIRST.saturating_mul(1 << self.attempts.min(5));
        let wait = doubled.min(RETRY_CAP);
        // Up to a quarter more, so that retries spread out.
        let jitter = wait.mul_f64(fastrand::f64() / 4.0);
        self.attempts += 1;
        self.at = Some(Instant::now() + wait + jitter);
    }

    fn wait(&mut self, wait: Duration) {
        self.attempts += 1;
        self.at = Some(Instant::now() + wait);
    }

    async fn sleep(&self) {
        match self.at {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_wait_longer_each_time_up_to_a_cap() {
        let mut retry = Retry::default();
        assert!(retry.due(), "the first attempt doesn't wait");
        let mut waits = Vec::new();
        for _ in 0..8 {
            let before = Instant::now();
            retry.back_off();
            waits.push(retry.at.unwrap() - before);
        }
        assert!(
            waits[0] >= RETRY_FIRST && waits[0] <= RETRY_FIRST * 5 / 4 + Duration::from_millis(5)
        );
        assert!(waits[1] > waits[0]);
        assert!(
            waits
                .iter()
                .all(|w| *w <= RETRY_CAP * 5 / 4 + Duration::from_millis(5))
        );
        assert!(!retry.due());
        retry.reset();
        assert!(retry.due());
    }
}
