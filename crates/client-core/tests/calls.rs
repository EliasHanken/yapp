//! Audio calls follow your voice seat (M2a slice 3a): joining connects with a pass from
//! the server, leaving or the seat moving away hangs up, mute and deafen act on the
//! call without reconnecting, and a dropped call comes back with a fresh pass. The
//! microphone and speakers you pick (slice 3b) are remembered, used from the start and
//! switched live, and a picked device that goes away is stood in for by the system
//! default until it's back. How a call is doing (slice 5) is sampled while it is up,
//! announced only when it changes, and can be copied as a report that names no one.
//!
//! The media server is outside our control, so both ends of it are fakes behind their
//! ports: [`FakeMediaServer`] on the server (it mints passes), [`FakeEngine`] in the app
//! (it records what client-core asks of the call). crates/media-livekit's tests run the
//! same flow against a real LiveKit.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{BACK_ONLINE, Env, PW, eventually};
use tokio::sync::Notify;
use url::Url;
use yapp_client_core::call::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, BoxFuture, Call, CallControls, CallEnd,
    CallEngine, CallError, CallEvent, CallEvents, CallQuality, CallState, CallStats, ChosenDevice,
    Connected, DeviceKind, DeviceSelection, HeardSpeaker, MeasuredPerson, MeasuredStats, MediaPass,
    NoiseFrames, PersonStats, Reception, Speaker, Warm,
};
use yapp_client_core::{
    ClientConfig, ClientError, ClientEvent, ClientHandle, ConnectionState, NoiseSuppression,
    VoiceChoice, VoiceInput,
};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium};
use yapp_protocol::http::MediaEngine;
use yapp_server::media::{Credential, MediaBackend, Occupant, Pass};

const T: Duration = Duration::from_secs(5);
const MEDIA_URL: &str = "wss://media.example.test";

/// The server's side: mints numbered passes, so a fresh one can be told from the last.
#[derive(Debug, Default)]
struct FakeMediaServer {
    minted: AtomicU32,
    /// Where the passes point; [`MEDIA_URL`] unless set.
    url: Option<&'static str>,
}

impl MediaBackend for FakeMediaServer {
    fn engine(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn admit(&self, _: &Pass) -> Credential {
        let n = self.minted.fetch_add(1, Ordering::SeqCst) + 1;
        Credential {
            url: self.url.unwrap_or(MEDIA_URL).into(),
            token: format!("pass-{n}"),
        }
    }

    fn occupants(&self) -> yapp_server::media::BoxFuture<'_, anyhow::Result<Vec<Occupant>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn evict<'a>(
        &'a self,
        _: &'a Occupant,
    ) -> yapp_server::media::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// One call the app asked the fake engine for.
#[derive(Debug)]
struct Placed {
    pass: MediaPass,
    /// The controls it started with, then each change.
    controls: Vec<CallControls>,
    /// The devices (ids) it started with, then after each switch that worked.
    devices: Vec<Ids>,
    /// Each switch asked for, whether it worked or not.
    switches: Vec<(DeviceKind, Option<String>)>,
    hung_up: bool,
    events: CallEvents,
}

/// The app's side: connects every call at once (or refuses the next few), and records it.
/// It can also hold connects until released, fail to open the devices, and hang up
/// forever.
#[derive(Debug, Default)]
struct FakeEngine {
    calls: Arc<Mutex<Vec<Placed>>>,
    refuse: AtomicU32,
    /// Connects started, including refused and abandoned ones.
    attempts: AtomicU32,
    /// While set, connects wait for [`FakeEngine::release`].
    hold: AtomicBool,
    released: Notify,
    /// Connects given up on (their future dropped) before finishing.
    abandoned: Arc<AtomicU32>,
    no_devices: AtomicBool,
    hang_up_forever: Arc<AtomicBool>,
    /// The microphones and speakers plugged in.
    plugged: Mutex<AudioDeviceLists>,
    /// Times the devices were listed.
    listings: AtomicU32,
    /// While set, listing fails.
    unlistable: AtomicBool,
    /// While set, switching the microphone fails as on Windows going back to the default.
    stuck_microphone: Arc<AtomicBool>,
    /// While set, switches wait for [`FakeEngine::finish_switches`].
    slow_switches: Arc<AtomicBool>,
    switches_finish: Arc<Notify>,
    /// What calls measure; see [`Stats`].
    stats: Arc<Stats>,
    /// Times the engine was asked to get ready ahead of a call.
    prepared: AtomicU32,
    /// What it got ready and is still held ([`Warm`]s not dropped yet).
    warm: Arc<AtomicU32>,
    /// While set, listings wait for [`FakeEngine::finish_listing`].
    slow_listing: AtomicBool,
    listing_finishes: Notify,
}

/// Counts down what an engine got ready when client-core lets it go.
struct Held(Arc<AtomicU32>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What the fake's calls measure, and how often they were asked.
#[derive(Debug, Default)]
struct Stats {
    now: Mutex<MeasuredStats>,
    /// While set, each sample sends one more bit per second than the last, so every
    /// sample differs.
    climbing: AtomicBool,
    /// Times any call was asked.
    samples: AtomicU32,
}

/// The microphone's and the speakers' ids, `None` for the system default.
type Ids = (Option<String>, Option<String>);

fn ids_of(devices: &DeviceSelection) -> Ids {
    let id = |d: &Option<ChosenDevice>| d.as_ref().map(|d| d.id.as_str().to_owned());
    (id(&devices.input), id(&devices.output))
}

/// Counts a connect dropped before it finished.
struct Abandon(Option<Arc<AtomicU32>>);

impl Drop for Abandon {
    fn drop(&mut self) {
        if let Some(abandoned) = self.0.take() {
            abandoned.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl CallEngine for FakeEngine {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        self.listings.fetch_add(1, Ordering::SeqCst);
        let unlistable = self.unlistable.load(Ordering::SeqCst);
        Box::pin(async move {
            while self.slow_listing.load(Ordering::SeqCst) {
                let finished = self.listing_finishes.notified();
                if !self.slow_listing.load(Ordering::SeqCst) {
                    break;
                }
                finished.await;
            }
            if unlistable {
                return Err(CallError::Devices("the fake can't list today".into()));
            }
            Ok(self.plugged.lock().unwrap().clone())
        })
    }

    fn prepare(&self, _: NoiseSuppression) -> BoxFuture<'_, Warm> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        self.warm.fetch_add(1, Ordering::SeqCst);
        let held = Held(self.warm.clone());
        Box::pin(async move { Warm::new(held) })
    }

    fn connect(
        &self,
        pass: MediaPass,
        controls: CallControls,
        devices: DeviceSelection,
        events: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>> {
        Box::pin(async move {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            let mut abandon = Abandon(Some(self.abandoned.clone()));
            while self.hold.load(Ordering::SeqCst) {
                let released = self.released.notified();
                if !self.hold.load(Ordering::SeqCst) {
                    break;
                }
                released.await;
            }
            abandon.0 = None;
            if self.no_devices.load(Ordering::SeqCst) {
                return Err(CallError::Devices("the fake has no microphone".into()));
            }
            let refused = self
                .refuse
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
            if refused {
                return Err(CallError::Connect("the fake refuses this one".into()));
            }
            let mut calls = self.calls.lock().unwrap();
            calls.push(Placed {
                pass,
                controls: vec![controls],
                devices: vec![ids_of(&devices)],
                switches: Vec::new(),
                hung_up: false,
                events,
            });
            let call: Box<dyn Call> = Box::new(FakeCall {
                calls: self.calls.clone(),
                index: calls.len() - 1,
                hang_up_forever: self.hang_up_forever.clone(),
                stuck_microphone: self.stuck_microphone.clone(),
                slow_switches: self.slow_switches.clone(),
                switches_finish: self.switches_finish.clone(),
                stats: self.stats.clone(),
            });
            Ok(Connected {
                call,
                input: Ok(()),
                output: Ok(()),
            })
        })
    }
}

struct FakeCall {
    calls: Arc<Mutex<Vec<Placed>>>,
    index: usize,
    hang_up_forever: Arc<AtomicBool>,
    stuck_microphone: Arc<AtomicBool>,
    slow_switches: Arc<AtomicBool>,
    switches_finish: Arc<Notify>,
    stats: Arc<Stats>,
}

impl Call for FakeCall {
    fn apply(&self, controls: CallControls) {
        self.calls.lock().unwrap()[self.index]
            .controls
            .push(controls);
    }

    fn use_device(
        &self,
        kind: DeviceKind,
        device: Option<ChosenDevice>,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        let id = device.map(|d| d.id.as_str().to_owned());
        self.calls.lock().unwrap()[self.index]
            .switches
            .push((kind, id.clone()));
        let (calls, index) = (self.calls.clone(), self.index);
        let stuck = kind == DeviceKind::Input && self.stuck_microphone.load(Ordering::SeqCst);
        let (slow, finish) = (self.slow_switches.clone(), self.switches_finish.clone());
        Box::pin(async move {
            while slow.load(Ordering::SeqCst) {
                let finished = finish.notified();
                if !slow.load(Ordering::SeqCst) {
                    break;
                }
                finished.await;
            }
            if stuck {
                return Err(CallError::RestartNeeded);
            }
            let mut calls = calls.lock().unwrap();
            let devices = &mut calls[index].devices;
            let mut now = devices.last().cloned().unwrap();
            match kind {
                DeviceKind::Input => now.0 = id,
                DeviceKind::Output => now.1 = id,
            }
            devices.push(now);
            Ok(())
        })
    }

    fn stats(&self) -> BoxFuture<'static, Result<MeasuredStats, CallError>> {
        let n = self.stats.samples.fetch_add(1, Ordering::SeqCst) + 1;
        let mut now = self.stats.now.lock().unwrap().clone();
        if self.stats.climbing.load(Ordering::SeqCst) {
            now.sent_bitrate = Some(n);
        }
        Box::pin(async move { Ok(now) })
    }

    fn hang_up(self: Box<Self>) -> BoxFuture<'static, ()> {
        self.calls.lock().unwrap()[self.index].hung_up = true;
        let forever = self.hang_up_forever.load(Ordering::SeqCst);
        Box::pin(async move {
            if forever {
                std::future::pending::<()>().await;
            }
        })
    }
}

impl FakeEngine {
    fn release(&self) {
        self.hold.store(false, Ordering::SeqCst);
        self.released.notify_waiters();
    }

    fn attempts(&self) -> u32 {
        self.attempts.load(Ordering::SeqCst)
    }

    fn placed(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    /// The pass, current controls and hang-up of call `i`.
    fn call(&self, i: usize) -> Option<(String, CallControls, bool)> {
        let calls = self.calls.lock().unwrap();
        let c = calls.get(i)?;
        Some((c.pass.token.clone(), *c.controls.last()?, c.hung_up))
    }

    fn controls_applied(&self, i: usize) -> usize {
        self.calls.lock().unwrap()[i].controls.len()
    }

    fn report(&self, i: usize, event: CallEvent) {
        self.calls.lock().unwrap()[i].events.send(event);
    }

    fn finish_listing(&self) {
        self.slow_listing.store(false, Ordering::SeqCst);
        self.listing_finishes.notify_waiters();
    }

    fn listings(&self) -> u32 {
        self.listings.load(Ordering::SeqCst)
    }

    fn prepared(&self) -> u32 {
        self.prepared.load(Ordering::SeqCst)
    }

    /// What it got ready that client-core still holds.
    fn warm(&self) -> u32 {
        self.warm.load(Ordering::SeqCst)
    }

    fn finish_switches(&self) {
        self.slow_switches.store(false, Ordering::SeqCst);
        self.switches_finish.notify_waiters();
    }

    /// The switches call `i` was asked for.
    fn switches(&self, i: usize) -> Vec<(DeviceKind, Option<String>)> {
        self.calls.lock().unwrap()[i].switches.clone()
    }

    /// The devices call `i` uses now.
    fn devices_of(&self, i: usize) -> Option<Ids> {
        let calls = self.calls.lock().unwrap();
        calls.get(i)?.devices.last().cloned()
    }

    /// Plug in exactly `lists`, without telling any call (as when none is up).
    fn plug_quietly(&self, lists: AudioDeviceLists) {
        *self.plugged.lock().unwrap() = lists;
    }

    /// Plug in exactly `lists`, and tell call `i`, as an engine does during a call.
    fn plug(&self, i: usize, lists: AudioDeviceLists) {
        self.plug_quietly(lists.clone());
        self.report(i, CallEvent::DevicesChanged(lists));
    }
}

fn audio_device(id: &str, name: &str, is_default: bool) -> AudioDevice {
    AudioDevice {
        id: AudioDeviceId::new(id),
        name: name.into(),
        is_default,
    }
}

/// A laptop's own microphone and speakers (the system's defaults), with a USB
/// microphone and headphones plugged in, or not.
fn laptop(usb_mic: Option<&str>, headphones: bool) -> AudioDeviceLists {
    let mut inputs = vec![audio_device("mic-1", "Built-in Microphone", true)];
    if let Some(id) = usb_mic {
        inputs.push(audio_device(id, "USB Microphone", false));
    }
    let mut outputs = vec![audio_device("spk-1", "Built-in Speakers", true)];
    if headphones {
        outputs.push(audio_device("hp-1", "Headphones", false));
    }
    AudioDeviceLists { inputs, outputs }
}

fn selection(input: Option<&str>, output: Option<&str>) -> Ids {
    (input.map(str::to_owned), output.map(str::to_owned))
}

/// Waits for call `i` to use `want`.
async fn uses(engine: &FakeEngine, i: usize, want: Ids) -> bool {
    eventually(T, || async { engine.devices_of(i).as_ref() == Some(&want) }).await
}

const OPEN: CallControls = CallControls {
    send: true,
    deafened: false,
    noise_suppression: NoiseSuppression::Strong,
};
const MUTED: CallControls = CallControls {
    send: false,
    deafened: false,
    noise_suppression: NoiseSuppression::Strong,
};

async fn env_with_media(pool: PgPool) -> (Env, Arc<FakeMediaServer>) {
    env_with(pool, FakeMediaServer::default()).await
}

async fn env_with(pool: PgPool, media: FakeMediaServer) -> (Env, Arc<FakeMediaServer>) {
    let media = Arc::new(media);
    let config = yapp_server::app::Config {
        media: Some(media.clone()),
        ..support::server_config()
    };
    (Env::with_config(pool, config).await, media)
}

/// `user` signed in on a device called `device`, whose calls go to `engine`.
async fn device(env: &Env, user: &str, device: &str, engine: &Arc<FakeEngine>) -> ClientHandle {
    device_via(env, env.origin(), user, device, engine).await
}

/// [`device`], talking to our server at `origin` (a [`FaultProxy`] in front of it).
async fn device_via(
    env: &Env,
    origin: Url,
    user: &str,
    device: &str,
    engine: &Arc<FakeEngine>,
) -> ClientHandle {
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(origin, device)
    };
    let c = ClientHandle::login(config, user, PW, None).await.unwrap();
    let up = || async { c.connection() == ConnectionState::Online };
    assert!(eventually(T, up).await);
    c
}

async fn voice_channel(env: &Env, c: &ClientHandle) -> ChannelId {
    c.create_channel(
        env.s.ws_a,
        "lounge",
        ChannelKind::Public,
        ChannelMedium::Voice,
    )
    .await
    .unwrap()
}

async fn state_becomes(c: &ClientHandle, state: CallState) -> bool {
    eventually(T, || async { c.call_state() == state }).await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_connects_with_the_servers_pass_and_leaving_hangs_up(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    assert_eq!(alice.call_state(), CallState::Idle);
    let lounge = voice_channel(&env, &alice).await;

    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.placed(), 1, "one call");
    {
        let calls = engine.calls.lock().unwrap();
        assert_eq!(calls[0].pass.url, MEDIA_URL);
        assert_eq!(
            calls[0].pass.token, "pass-1",
            "the pass that came with joining"
        );
        assert_eq!(
            calls[0].controls,
            vec![OPEN],
            "sending and hearing from the start"
        );
    }

    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    assert!(engine.call(0).unwrap().2, "hung up");
    assert_eq!(engine.placed(), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn mute_deafen_and_push_to_talk_act_on_the_call_without_reconnecting(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let now = |want: CallControls| {
        let engine = engine.clone();
        move || {
            let engine = engine.clone();
            async move { engine.call(0).is_some_and(|(_, c, _)| c == want) }
        }
    };

    alice.set_self_mute(true).await.unwrap();
    assert!(eventually(T, now(MUTED)).await, "muted: not sending");
    alice.set_self_deaf(true).await.unwrap();
    let deaf = CallControls {
        deafened: true,
        ..MUTED
    };
    assert!(
        eventually(T, now(deaf)).await,
        "deafened: hearing nobody, and muted"
    );
    alice.set_self_deaf(false).await.unwrap();
    assert!(eventually(T, now(MUTED)).await, "still muted by choice");
    alice.set_self_mute(false).await.unwrap();
    assert!(eventually(T, now(OPEN)).await);

    alice.set_voice_input(VoiceInput::PushToTalk).await.unwrap();
    assert!(
        eventually(T, now(MUTED)).await,
        "push-to-talk: silent until held"
    );
    alice.set_talking(true);
    assert!(eventually(T, now(OPEN)).await, "held: sending");
    alice.set_talking(false);
    assert!(eventually(T, now(MUTED)).await);

    assert_eq!(engine.placed(), 1, "all on the same call");
    assert_eq!(alice.call_state(), CallState::Connected);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_muted_join_never_sends(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.set_self_mute(true).await.unwrap();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(
        engine.calls.lock().unwrap()[0].controls,
        vec![MUTED],
        "muted from the first moment, not unmuted then muted"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_call_follows_the_seat_to_another_device(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (on_laptop, on_desktop) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let laptop = device(&env, "alice", "laptop", &on_laptop).await;
    let desktop = device(&env, "alice", "desktop", &on_desktop).await;
    let lounge = voice_channel(&env, &laptop).await;
    // The desktop reconnects for the new channel: join once it's back.
    let join = |c: &ClientHandle| {
        let c = c.clone();
        move || {
            let c = c.clone();
            async move { c.join_voice(lounge).await.is_ok() }
        }
    };

    assert!(eventually(T, join(&laptop)).await);
    assert!(state_becomes(&laptop, CallState::Connected).await);
    assert_eq!(desktop.call_state(), CallState::Idle, "the seat isn't here");
    assert_eq!(on_desktop.placed(), 0);

    assert!(eventually(T, join(&desktop)).await);
    assert!(state_becomes(&desktop, CallState::Connected).await);
    assert!(
        state_becomes(&laptop, CallState::Idle).await,
        "the laptop hangs up"
    );
    assert!(on_laptop.call(0).unwrap().2);
    assert_eq!(on_laptop.placed(), 1, "and doesn't come back");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_dropped_call_comes_back_with_a_fresh_pass(pool: PgPool) {
    let (env, media) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    alice.set_self_mute(true).await.unwrap();
    let muted = || async { engine.call(0).is_some_and(|(_, c, _)| c == MUTED) };
    assert!(eventually(T, muted).await);

    let mut events = alice.events();
    engine.report(0, CallEvent::Reconnecting);
    assert!(
        state_becomes(&alice, CallState::Reconnecting).await,
        "the engine is on it"
    );
    engine.report(0, CallEvent::Reconnected);
    assert!(state_becomes(&alice, CallState::Connected).await);
    let told = tokio::time::timeout(T, async {
        while events.recv().await.unwrap() != ClientEvent::CallChanged {}
    });
    told.await.expect("changes are announced");

    engine.report(0, CallEvent::Ended(CallEnd::Lost));
    let again = || async { engine.placed() == 2 && alice.call_state() == CallState::Connected };
    assert!(eventually(T, again).await, "connected again");
    let (token, controls, _) = engine.call(1).unwrap();
    assert_eq!(token, "pass-2", "with a fresh pass from the server");
    assert_eq!(media.minted.load(Ordering::SeqCst), 2);
    assert_eq!(controls, MUTED, "still muted");
    assert!(engine.call(0).unwrap().2, "the old call was let go");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_that_fails_to_connect_is_tried_again(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.refuse.store(2, Ordering::SeqCst);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.call(0).unwrap().0, "pass-3", "a fresh pass each try");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_is_speaking_is_named_by_user(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let (a, b) = (env.s.alice, env.s.bob);
    let heard = |identity: String, level| HeardSpeaker { identity, level };

    let mut events = alice.events();
    engine.report(
        0,
        CallEvent::Speakers(vec![
            heard(b.to_string(), 0.25),
            heard("a-bot-not-ours".into(), 0.9),
            heard(a.to_string(), 0.75),
        ]),
    );
    let told = tokio::time::timeout(T, async {
        while events.recv().await.unwrap() != ClientEvent::SpeakingChanged {}
    });
    told.await.expect("announced");
    assert_eq!(
        alice.speakers(),
        vec![Speaker {
            user: b,
            level: 0.25
        }],
        "you come from this device's own measure, not the media server's"
    );
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(eventually(T, || async { alice.is_speaking(a) }).await);
    assert_eq!(
        alice.speakers(),
        vec![
            Speaker {
                user: a,
                level: 0.5
            },
            Speaker {
                user: b,
                level: 0.25
            }
        ],
        "ours only, loudest first"
    );
    assert!(alice.is_speaking(b));

    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    assert!(alice.speakers().is_empty(), "nobody, outside a call");
}

/// Lets everything that can run now run, with the clock stopped
/// (`tokio::time::pause`), until `check` holds; false if it never does. Yielding keeps
/// this task ready, so the paused clock never jumps ahead on its own.
async fn settles(check: impl Fn() -> bool) -> bool {
    for _ in 0..10_000 {
        if check() {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

/// How long someone who stopped speaking still shows (client-core's hold).
const HOLD: Duration = Duration::from_millis(300);

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_who_stops_speaking_shows_a_moment_longer(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let (a, b) = (env.s.alice, env.s.bob);
    let bob_speaks = CallEvent::Speakers(vec![HeardSpeaker {
        identity: b.to_string(),
        level: 0.25,
    }]);

    // From here nothing waits on the network: the clock moves only when told.
    tokio::time::pause();
    engine.report(0, bob_speaks);
    assert!(settles(|| alice.is_speaking(b)).await);
    engine.report(0, CallEvent::Speakers(Vec::new()));
    // Something after it, so that it has surely been taken in.
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(settles(|| alice.is_speaking(a)).await);
    assert!(alice.is_speaking(b), "still lit right after");
    tokio::time::advance(HOLD - Duration::from_millis(10)).await;
    assert!(
        !settles(|| !alice.is_speaking(b)).await,
        "lit through the hold"
    );
    tokio::time::advance(Duration::from_millis(20)).await;
    assert!(settles(|| !alice.is_speaking(b)).await, "then dark");
    assert!(alice.is_speaking(a), "you're still speaking");
    tokio::time::resume();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_who_mutes_goes_dark_at_once(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (engine, bobs) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", "alice", &engine).await;
    let bob = device(&env, "bob", "bob", &bobs).await;
    let lounge = voice_channel(&env, &alice).await;
    // bob's device reconnects for the new channel: join once it's back.
    assert!(eventually(T, || async { bob.join_voice(lounge).await.is_ok() }).await);
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let b = env.s.bob;
    let bob_speaks = || {
        CallEvent::Speakers(vec![HeardSpeaker {
            identity: b.to_string(),
            level: 0.25,
        }])
    };
    engine.report(0, bob_speaks());
    assert!(eventually(T, || async { alice.is_speaking(b) }).await);

    bob.set_self_mute(true).await.unwrap();
    let muted = || {
        alice
            .voice_in(lounge)
            .iter()
            .any(|s| s.user_id == b && s.self_mute)
    };
    assert!(
        eventually(T, || async { muted() }).await,
        "alice sees bob muted"
    );
    // Without the hold: the clock doesn't move, and bob goes dark anyway.
    tokio::time::pause();
    assert!(settles(|| !alice.is_speaking(b)).await, "dark at once");
    // Audio still on its way, or a late report, doesn't light him again.
    engine.report(0, bob_speaks());
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(settles(|| alice.is_speaking(env.s.alice)).await);
    assert!(!alice.is_speaking(b), "muted");
    tokio::time::resume();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muted_you_never_show_as_speaking(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let (a, b) = (env.s.alice, env.s.bob);
    let applied = |want: CallControls| {
        let engine = engine.clone();
        move || {
            let engine = engine.clone();
            async move { engine.call(0).is_some_and(|(_, c, _)| c == want) }
        }
    };

    // Speaking, then muted: dark at once, without the hold.
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(eventually(T, || async { alice.is_speaking(a) }).await);
    alice.set_self_mute(true).await.unwrap();
    assert!(eventually(T, applied(MUTED)).await);
    assert!(!alice.is_speaking(a), "dark as the mute is applied");

    // Whatever the engine says while muted.
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    engine.report(
        0,
        CallEvent::Speakers(vec![HeardSpeaker {
            identity: b.to_string(),
            level: 0.25,
        }]),
    );
    assert!(eventually(T, || async { alice.is_speaking(b) }).await);
    assert!(!alice.is_speaking(a), "muted");

    alice.set_self_mute(false).await.unwrap();
    assert!(eventually(T, applied(OPEN)).await);
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(
        eventually(T, || async { alice.is_speaking(a) }).await,
        "unmuted"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_a_media_service_you_are_in_voice_without_a_call(pool: PgPool) {
    let env = Env::new(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Unavailable).await);
    assert_eq!(engine.placed(), 0);
    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn shutting_the_client_down_hangs_up(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let applied = engine.controls_applied(0);
    alice.shutdown().await;
    assert!(engine.call(0).unwrap().2, "hung up before shutdown returns");
    assert_eq!(engine.controls_applied(0), applied);
}

/// Our server stops answering (down, overloaded, or a network that eats its replies)
/// while the media server is fine: what you do to your call still happens at once.
async fn unanswered(pool: PgPool) -> (Env, FaultProxy, Arc<FakeEngine>, ClientHandle) {
    let (env, _) = env_with_media(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = device_via(&env, origin, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    proxy.set_blackhole_downstream(true);
    (env, proxy, engine, alice)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn leaving_hangs_up_before_the_server_answers(pool: PgPool) {
    let (_env, _proxy, engine, alice) = unanswered(pool).await;
    let leaving = tokio::spawn({
        let alice = alice.clone();
        async move { alice.leave_voice().await }
    });
    let hung_up = || async { engine.call(0).unwrap().2 };
    assert!(eventually(T, hung_up).await, "the microphone stops at once");
    assert!(state_becomes(&alice, CallState::Idle).await);
    assert!(
        !leaving.is_finished(),
        "while the server still hasn't answered"
    );
    leaving.abort();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muting_acts_before_the_server_answers_and_unmuting_waits_for_it(pool: PgPool) {
    let (_env, _proxy, engine, alice) = unanswered(pool).await;
    let muting = tokio::spawn({
        let alice = alice.clone();
        async move { alice.set_self_mute(true).await }
    });
    let now = |want: CallControls| {
        let engine = engine.clone();
        move || {
            let engine = engine.clone();
            async move { engine.call(0).is_some_and(|(_, c, _)| c == want) }
        }
    };
    assert!(eventually(T, now(MUTED)).await, "muted at once");
    assert!(
        !muting.is_finished(),
        "while the server still hasn't answered"
    );
    muting.abort();

    let deafening = tokio::spawn({
        let alice = alice.clone();
        async move { alice.set_self_deaf(true).await }
    });
    let deaf = CallControls {
        deafened: true,
        ..MUTED
    };
    assert!(eventually(T, now(deaf)).await, "deafened at once");
    deafening.abort();

    let unmuting = tokio::spawn({
        let alice = alice.clone();
        async move {
            alice.set_self_deaf(false).await?;
            alice.set_self_mute(false).await
        }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        engine.call(0).unwrap().1,
        deaf,
        "louder waits for the server: others' view of you is never quieter than you are"
    );
    unmuting.abort();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn leaving_while_connecting_gives_the_connect_up(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.hold.store(true, Ordering::SeqCst);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(eventually(T, || async { engine.attempts() == 1 }).await);
    assert_eq!(alice.call_state(), CallState::Connecting);

    alice.leave_voice().await.unwrap();
    assert!(
        state_becomes(&alice, CallState::Idle).await,
        "without waiting for the media server"
    );
    assert_eq!(
        engine.abandoned.load(Ordering::SeqCst),
        1,
        "the connect was dropped"
    );
    engine.release();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(engine.placed(), 0, "no call came of it");
}

/// alice's device behind a proxy whose answers can be held back, and bob watching the
/// lounge from his own.
async fn held_back(pool: PgPool) -> (Env, FaultProxy, Arc<FakeEngine>, ClientHandle, ClientHandle) {
    let (env, _) = env_with_media(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = device_via(&env, origin, "alice", "alice", &engine).await;
    let bob = env.client("bob").await;
    let online = || async { bob.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    (env, proxy, engine, alice, bob)
}

/// What bob sees of alice's seat in `room`: (muted, deafened).
fn seen_by(bob: &ClientHandle, alice: &ClientHandle, room: ChannelId) -> Option<(bool, bool)> {
    let alice = alice.user().id;
    bob.voice_in(room)
        .iter()
        .find(|s| s.user_id == alice)
        .map(|s| (s.self_mute, s.self_deaf))
}

/// Muting while the join is still on its way: the join told the server "unmuted", so
/// the mute is sent once the seat is there, and the microphone never opens meanwhile.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muting_while_the_join_is_on_its_way_stays_muted(pool: PgPool) {
    let (env, proxy, engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    proxy.set_holding_downstream(true);
    let joining = tokio::spawn({
        let alice = alice.clone();
        async move { alice.join_voice(lounge).await }
    });
    let seated = || async { seen_by(&bob, &alice, lounge).is_some() };
    assert!(eventually(T, seated).await, "the server has the seat");
    alice.set_self_mute(true).await.unwrap();
    proxy.set_holding_downstream(false);
    joining.await.unwrap().unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    let told = || async { seen_by(&bob, &alice, lounge) == Some((true, false)) };
    assert!(eventually(T, told).await, "the server learns the mute");
    assert!(alice.voice_choice().self_mute);
    let sent = engine.calls.lock().unwrap()[0]
        .controls
        .iter()
        .any(|c| c.send);
    assert!(!sent, "the microphone never opened");
}

/// Mute, then unmute before the mute is answered: the unmute goes after it, so the
/// server ends where you did, unmuted.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_last_of_quick_changes_wins(pool: PgPool) {
    let (env, proxy, _engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    let trail = Trail::of(&alice, lounge);
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    proxy.set_holding_downstream(true);
    trail.mark("holding");
    let muting = tokio::spawn({
        let alice = alice.clone();
        async move { alice.set_self_mute(true).await }
    });
    let muted = || async { seen_by(&bob, &alice, lounge) == Some((true, false)) };
    assert!(
        eventually(T, muted).await,
        "the server has the mute, unanswered"
    );
    trail.mark("bob sees muted; unmuting");
    let unmuting = tokio::spawn({
        let alice = alice.clone();
        async move { alice.set_self_mute(false).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        seen_by(&bob, &alice, lounge),
        Some((true, false)),
        "the unmute waits for the mute's answer"
    );
    trail.mark("releasing");
    proxy.set_holding_downstream(false);
    muting.await.unwrap().unwrap();
    trail.mark("muting done");
    unmuting.await.unwrap().unwrap();
    trail.mark("unmuting done");
    let unmuted = || async {
        seen_by(&bob, &alice, lounge) == Some((false, false))
            && alice.voice_choice() == VoiceChoice::default()
    };
    assert!(
        eventually(T, unmuted).await,
        "where you ended: bob sees {:?} (bob {:?}, seats known {}); alice {:?}: {}\n{}",
        seen_by(&bob, &alice, lounge),
        bob.connection(),
        bob.voice_known(),
        alice.connection(),
        alice.voice_debug(),
        trail.dump()
    );
}

/// What a device held of its voice after each of its events, and when, for a failing
/// test to print.
struct Trail {
    start: tokio::time::Instant,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Trail {
    fn of(c: &ClientHandle, room: ChannelId) -> Trail {
        let start = tokio::time::Instant::now();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let mut events = c.events();
        let (c, held) = (c.clone(), lines.clone());
        let names = [(c.user().id.to_string(), "me"), (room.to_string(), "room")];
        tokio::spawn(async move {
            let mut last = String::new();
            loop {
                let event = match events.recv().await {
                    Ok(e) => format!("{e:?}"),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        format!("lagged {n}")
                    }
                    Err(_) => return,
                };
                let mut now = format!("{:?} {}", c.connection(), c.voice_debug());
                for (id, name) in &names {
                    now = now.replace(id.as_str(), name);
                }
                for (long, short) in [("VoiceChoice ", ""), ("VoiceStateDto ", "")] {
                    now = now.replace(long, short);
                }
                if now != last {
                    let ms = start.elapsed().as_millis();
                    let event: String = event.chars().take(40).collect();
                    held.lock().unwrap().push(format!("{ms:>6} {event}: {now}"));
                    last = now;
                }
            }
        });
        Trail { start, lines }
    }

    fn mark(&self, what: &str) {
        let ms = self.start.elapsed().as_millis();
        self.lines
            .lock()
            .unwrap()
            .push(format!("{ms:>6} -- {what}"));
    }

    fn dump(&self) -> String {
        self.lines.lock().unwrap().join("\n")
    }
}

/// A mute made while disconnected is kept (not an error: nothing is sent), and
/// reaches the server once the connection is back, without trying again by hand.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_made_offline_reaches_the_server_once_back(pool: PgPool) {
    let (env, proxy, _engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    let seated = || async { seen_by(&bob, &alice, lounge) == Some((false, false)) };
    assert!(eventually(T, seated).await);

    proxy.set_accepting(false);
    proxy.cut_all().await;
    let offline = || async { alice.connection() != ConnectionState::Online };
    assert!(eventually(T, offline).await);
    alice.set_self_mute(true).await.expect("kept, not an error");
    assert!(alice.voice_choice().self_mute, "acts at once");
    proxy.set_accepting(true);

    let told = || async {
        seen_by(&bob, &alice, lounge) == Some((true, false)) && !alice.voice_out_of_step()
    };
    assert!(
        eventually(BACK_ONLINE, told).await,
        "told once back: bob sees {:?}; alice {}",
        seen_by(&bob, &alice, lounge),
        alice.voice_debug()
    );
    assert!(!alice.mic_open(), "the microphone stays shut");
}

/// Whether no call `engine` placed ever sent from the microphone.
fn never_sent(engine: &FakeEngine) -> bool {
    let calls = engine.calls.lock().unwrap();
    calls.iter().all(|c| c.controls.iter().all(|c| !c.send))
}

/// alice sets her mute to `on`, in the background.
fn mute_soon(alice: &ClientHandle, on: bool) -> tokio::task::JoinHandle<Result<(), ClientError>> {
    let alice = alice.clone();
    tokio::spawn(async move { alice.set_self_mute(on).await })
}

/// alice joins `room`, in the background.
fn join_soon(
    alice: &ClientHandle,
    room: ChannelId,
) -> tokio::task::JoinHandle<Result<(), ClientError>> {
    let alice = alice.clone();
    tokio::spawn(async move { alice.join_voice(room).await })
}

/// A join that fails while a change is on its way leaves nothing of it behind: the next
/// join carries your latest choice, never one from before.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failed_join_leaves_nothing_to_reopen_the_microphone(pool: PgPool) {
    let (env, proxy, engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.set_self_mute(true).await.unwrap();
    proxy.set_holding_downstream(true);
    let failing = join_soon(&alice, ChannelId::new());
    // The join is on its way (its answer is held back however long this takes).
    tokio::time::sleep(Duration::from_millis(300)).await;
    alice.set_self_mute(false).await.unwrap();
    proxy.set_holding_downstream(false);
    assert!(failing.await.unwrap().is_err(), "no such room");

    alice.set_self_mute(true).await.unwrap();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let muted = || async { seen_by(&bob, &alice, lounge) == Some((true, false)) };
    assert!(eventually(T, muted).await, "joined muted, as last chosen");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(never_sent(&engine), "the microphone never opened");
}

/// Unmute, then mute before the unmute is answered: you end muted, and the microphone
/// never opens on the way (the unmute's answer is older than the mute).
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn unmuting_then_muting_quickly_ends_muted(pool: PgPool) {
    let (env, proxy, engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.set_self_mute(true).await.unwrap();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    proxy.set_holding_downstream(true);
    let unmuting = mute_soon(&alice, false);
    let unmuted = || async { seen_by(&bob, &alice, lounge) == Some((false, false)) };
    assert!(
        eventually(T, unmuted).await,
        "the server has the unmute, unanswered"
    );
    let muting = mute_soon(&alice, true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    proxy.set_holding_downstream(false);
    unmuting.await.unwrap().unwrap();
    muting.await.unwrap().unwrap();
    let muted = || async {
        seen_by(&bob, &alice, lounge) == Some((true, false)) && alice.voice_choice().self_mute
    };
    assert!(eventually(T, muted).await, "where you ended");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(never_sent(&engine), "the microphone never opened");
}

/// Muting while moving to another room: the mute is for the seat you move to, after
/// the move, not for the one you're leaving.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muting_while_moving_mutes_the_new_seat(pool: PgPool) {
    let (env, proxy, _engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    let den = alice
        .create_channel(env.s.ws_a, "den", ChannelKind::Public, ChannelMedium::Voice)
        .await
        .unwrap();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    proxy.set_holding_downstream(true);
    let moving = join_soon(&alice, den);
    let moved = || async { seen_by(&bob, &alice, den).is_some() };
    assert!(eventually(T, moved).await, "the server has the move");
    alice.set_self_mute(true).await.unwrap();
    proxy.set_holding_downstream(false);
    moving.await.unwrap().unwrap();
    let muted = || async { seen_by(&bob, &alice, den) == Some((true, false)) };
    assert!(eventually(T, muted).await, "muted where you are now");
    assert!(alice.voice_choice().self_mute);
}

/// A mute pressed at any moment around a join is never lost: whether the join carries
/// it or it follows the join.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_pressed_as_the_join_lands_is_never_lost(pool: PgPool) {
    let (env, _proxy, _engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    for round in 0..8u64 {
        alice.set_self_mute(false).await.unwrap();
        let joining = join_soon(&alice, lounge);
        tokio::time::sleep(Duration::from_millis(round * 4)).await;
        alice.set_self_mute(true).await.unwrap();
        joining.await.unwrap().unwrap();
        let muted = || async {
            seen_by(&bob, &alice, lounge) == Some((true, false)) && alice.voice_choice().self_mute
        };
        assert!(eventually(T, muted).await, "round {round}");
        alice.leave_voice().await.unwrap();
        let gone = || async { seen_by(&bob, &alice, lounge).is_none() };
        assert!(eventually(T, gone).await);
    }
}

/// A join that lands has joined, even if a change made while it was on its way can't
/// be told after it (here the seat is gone again by then): that's for
/// `voice_out_of_step` to say, not the join.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_join_that_lands_joined_even_if_the_mute_after_it_cant_be_told(pool: PgPool) {
    let (env, proxy, engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    let laptop = device(&env, "alice", "laptop", &Arc::new(FakeEngine::default())).await;
    proxy.set_holding_downstream(true);
    let joining = join_soon(&alice, lounge);
    let seated = || async { seen_by(&bob, &alice, lounge).is_some() };
    assert!(eventually(T, seated).await, "the server has the seat");
    alice.set_self_mute(true).await.unwrap();
    laptop.leave_voice().await.unwrap();
    let gone = || async { seen_by(&bob, &alice, lounge).is_none() };
    assert!(eventually(T, gone).await, "left from the laptop");
    proxy.set_holding_downstream(false);
    assert!(joining.await.unwrap().is_ok(), "the join itself worked");
    let settled = || async { alice.my_voice_channel().is_none() && !alice.voice_out_of_step() };
    assert!(eventually(T, settled).await);
    assert!(alice.voice_choice().self_mute, "your choice stays");
    assert!(never_sent(&engine), "the microphone never opened");
}

/// Leaving while a join is on its way leaves nothing of it behind: a mute made
/// meanwhile stays your choice, and nothing still waiting for its echo holds you muted
/// on the next join.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn leaving_during_a_join_leaves_nothing_of_it_behind(pool: PgPool) {
    let (env, proxy, _engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    proxy.set_holding_downstream(true);
    let joining = join_soon(&alice, lounge);
    let seated = || async { seen_by(&bob, &alice, lounge).is_some() };
    assert!(eventually(T, seated).await, "the server has the seat");
    alice.set_self_mute(true).await.unwrap();
    let leaving = tokio::spawn({
        let alice = alice.clone();
        async move { alice.leave_voice().await }
    });
    // Out on this device at once; the leave itself waits for the join.
    tokio::time::sleep(Duration::from_millis(200)).await;
    proxy.set_holding_downstream(false);
    joining.await.unwrap().unwrap();
    leaving.await.unwrap().unwrap();
    let gone = || async { seen_by(&bob, &alice, lounge).is_none() };
    assert!(eventually(T, gone).await, "left");
    assert!(alice.voice_choice().self_mute, "your choice stays");

    alice.set_self_mute(false).await.unwrap();
    alice.join_voice(lounge).await.unwrap();
    let open = || async {
        seen_by(&bob, &alice, lounge) == Some((false, false))
            && alice.voice_choice() == VoiceChoice::default()
    };
    assert!(
        eventually(Duration::from_secs(2), open).await,
        "unmuted at once: nothing held over from the join before"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muting_while_connecting_holds_once_connected(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.hold.store(true, Ordering::SeqCst);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(eventually(T, || async { engine.attempts() == 1 }).await);
    alice.set_self_mute(true).await.unwrap();
    engine.release();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let muted = || async { engine.call(0).is_some_and(|(_, c, _)| c == MUTED) };
    assert!(eventually(T, muted).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_microphone_that_wont_open_waits_for_you_to_act(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.no_devices.store(true, Ordering::SeqCst);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::NoDevices).await);
    // Past the first few retries' waits: no new attempt (each would reopen the device).
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(engine.attempts(), 1, "not tried again by itself");

    alice.retry_call();
    assert!(
        eventually(T, || async { engine.attempts() == 2 }).await,
        "asked: tried"
    );
    assert!(state_becomes(&alice, CallState::NoDevices).await);

    engine.no_devices.store(false, Ordering::SeqCst);
    alice.join_voice(lounge).await.unwrap();
    assert!(
        state_becomes(&alice, CallState::Connected).await,
        "joining again tries again"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_hang_up_that_never_finishes_doesnt_hold_up_shutting_down(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.hang_up_forever.store(true, Ordering::SeqCst);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    tokio::time::timeout(Duration::from_secs(4), alice.shutdown())
        .await
        .expect("shutdown gives up on the hang-up");
    assert!(engine.call(0).unwrap().2, "it was asked to hang up");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_devices_you_pick_are_remembered_and_used_from_the_start(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, "alice", "alice", &engine).await;
    assert!(
        alice.audio_devices().inputs.is_empty(),
        "nothing listed until asked"
    );
    let mut events = alice.events();
    let listed = alice.refresh_audio_devices().await;
    assert_eq!(listed.inputs, laptop(Some("usb-1"), true).inputs);
    assert_eq!(listed.outputs, laptop(Some("usb-1"), true).outputs);
    assert_eq!(
        listed.input.chosen, None,
        "the system default until you pick"
    );
    assert_eq!(engine.placed(), 0, "listing opens no call");
    let told = tokio::time::timeout(T, async {
        while events.recv().await.unwrap() != ClientEvent::AudioDevicesChanged {}
    });
    told.await.expect("a new list is announced");

    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    alice
        .set_output_device(Some(&AudioDeviceId::new("hp-1")))
        .await
        .unwrap();
    let chosen = alice.audio_devices();
    assert_eq!(
        chosen.input.chosen.as_ref().map(|c| c.name.as_str()),
        Some("USB Microphone")
    );
    assert_eq!(chosen.input.using, Some(AudioDeviceId::new("usb-1")));
    assert!(!chosen.input.missing);
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(
        alice.audio_devices().output.chosen.map(|c| c.id),
        Some(AudioDeviceId::new("hp-1")),
        "remembered"
    );
    assert!(
        eventually(T, || async {
            alice.connection() == ConnectionState::Online
        })
        .await
    );
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(
        engine.calls.lock().unwrap()[0].devices,
        vec![selection(Some("usb-1"), Some("hp-1"))],
        "the call opens the picked devices, not the defaults first"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn picking_devices_during_a_call_switches_without_reconnecting(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.devices_of(0), Some(selection(None, None)));
    assert!(
        !alice.audio_devices().inputs.is_empty(),
        "a call lists the devices"
    );

    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    assert!(uses(&engine, 0, selection(Some("usb-1"), None)).await);
    alice
        .set_output_device(Some(&AudioDeviceId::new("hp-1")))
        .await
        .unwrap();
    assert!(uses(&engine, 0, selection(Some("usb-1"), Some("hp-1"))).await);
    alice.set_input_device(None).await.unwrap();
    assert!(
        uses(&engine, 0, selection(None, Some("hp-1"))).await,
        "back to following the system"
    );
    assert_eq!(engine.placed(), 1, "all on the same call");
    assert_eq!(alice.call_state(), CallState::Connected);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_picked_device_that_goes_away_is_stood_in_for_until_it_is_back(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.refresh_audio_devices().await;
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.devices_of(0), Some(selection(Some("usb-1"), None)));

    let mut events = alice.events();
    engine.plug(0, laptop(None, true));
    assert!(
        uses(&engine, 0, selection(None, None)).await,
        "the system default stands in"
    );
    let now = alice.audio_devices();
    assert!(now.input.missing, "and the app can say why");
    assert_eq!(now.input.using, None);
    assert_eq!(
        now.input.chosen.map(|c| c.id),
        Some(AudioDeviceId::new("usb-1")),
        "the pick is kept"
    );
    let told = tokio::time::timeout(T, async {
        while events.recv().await.unwrap() != ClientEvent::AudioDevicesChanged {}
    });
    told.await.expect("announced");

    // Plugged in again, the system may give it another id; its name is the same.
    engine.plug(0, laptop(Some("usb-2"), true));
    assert!(
        uses(&engine, 0, selection(Some("usb-2"), None)).await,
        "back on the picked microphone"
    );
    assert!(!alice.audio_devices().input.missing);
    assert_eq!(engine.placed(), 1, "without reconnecting");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_picked_device_unplugged_between_calls_isnt_asked_for(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.refresh_audio_devices().await;
    alice
        .set_output_device(Some(&AudioDeviceId::new("hp-1")))
        .await
        .unwrap();
    engine.plug_quietly(laptop(Some("usb-1"), false));

    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(
        engine.calls.lock().unwrap()[0].devices,
        vec![selection(None, None)],
        "the call starts on the default speakers"
    );
    assert!(alice.audio_devices().output.missing);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_saved_pick_whose_id_now_names_another_device_isnt_used(pool: PgPool) {
    // Linux numbers devices by position: unplug the headset, and the next device moves
    // into its number.
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let mut lists = laptop(None, false);
    lists
        .inputs
        .push(audio_device("index:2", "USB Headset", false));
    engine.plug_quietly(lists);
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.refresh_audio_devices().await;
    alice
        .set_input_device(Some(&AudioDeviceId::new("index:2")))
        .await
        .unwrap();
    let mut lists = laptop(None, false);
    lists
        .inputs
        .push(audio_device("index:2", "USB Microphone", false));
    engine.plug_quietly(lists);

    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(
        engine.devices_of(0),
        Some(selection(None, None)),
        "not a microphone you never picked"
    );
    assert!(
        alice.audio_devices().input.missing,
        "and says the pick is gone"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn picking_a_device_from_a_stale_list_is_refused(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    let unlisted = alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await;
    assert!(
        matches!(unlisted, Err(ClientError::NotFound)),
        "nothing listed yet: {unlisted:?}"
    );
    alice.refresh_audio_devices().await;
    engine.plug_quietly(laptop(None, true));
    alice.refresh_audio_devices().await;
    let gone = alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await;
    assert!(matches!(gone, Err(ClientError::NotFound)), "{gone:?}");
    assert_eq!(alice.audio_devices().input.chosen, None, "nothing kept");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_switch_that_fails_is_shown_and_not_retried_until_the_pick_changes(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.refresh_audio_devices().await;
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    // As on Windows: back to the system default needs a restart of the app.
    engine.stuck_microphone.store(true, Ordering::SeqCst);
    alice.set_input_device(None).await.unwrap();
    let shown = || async { alice.audio_devices().input.switch_failed.is_some() };
    assert!(eventually(T, shown).await, "the app can say why");
    // Only the speakers change: they switch, the microphone isn't tried again.
    alice
        .set_output_device(Some(&AudioDeviceId::new("hp-1")))
        .await
        .unwrap();
    assert!(uses(&engine, 0, selection(Some("usb-1"), Some("hp-1"))).await);
    alice.set_self_mute(true).await.unwrap();
    alice.set_self_mute(false).await.unwrap();
    let microphone_switches = || {
        engine
            .switches(0)
            .iter()
            .filter(|(kind, _)| *kind == DeviceKind::Input)
            .count()
    };
    assert_eq!(microphone_switches(), 1, "not retried on every wake");
    let now = alice.audio_devices();
    assert!(now.input.switch_failed.is_some());
    assert!(now.output.switch_failed.is_none(), "the speakers switched");

    engine.stuck_microphone.store(false, Ordering::SeqCst);
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    let cleared = || async { alice.audio_devices().input.switch_failed.is_none() };
    assert!(eventually(T, cleared).await, "a new pick tries again");
    assert_eq!(microphone_switches(), 2);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_slow_switch_doesnt_hold_up_muting_or_leaving(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    engine.slow_switches.store(true, Ordering::SeqCst);
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    assert!(eventually(T, || async { !engine.switches(0).is_empty() }).await);
    // Well within the driver's 2 s patience with a switch: not waiting for it.
    const SOON: Duration = Duration::from_millis(500);
    alice.set_self_mute(true).await.unwrap();
    let muted = || async { engine.call(0).is_some_and(|(_, c, _)| c == MUTED) };
    assert!(eventually(SOON, muted).await, "muted while the switch runs");

    alice.leave_voice().await.unwrap();
    let idle = || async { alice.call_state() == CallState::Idle };
    assert!(eventually(SOON, idle).await, "left while the switch runs");
    assert!(engine.call(0).unwrap().2, "hung up");
    engine.finish_switches();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_listing_that_fails_keeps_the_last_list(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.refresh_audio_devices().await;
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    engine.unlistable.store(true, Ordering::SeqCst);
    let now = alice.refresh_audio_devices().await;
    assert_eq!(now.inputs.len(), 2, "the last list stands");
    assert!(!now.input.missing, "the pick isn't taken for gone");

    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.devices_of(0), Some(selection(Some("usb-1"), None)));
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// What the fake measures: a call going well, hearing bob and a bot that isn't ours.
fn going_well(bob: yapp_domain::UserId) -> MeasuredStats {
    let reception = Reception {
        jitter: Some(ms(4)),
        loss: Some(0.002),
        bitrate: Some(32_000),
    };
    MeasuredStats {
        round_trip: Some(ms(40)),
        sent_bitrate: Some(31_000),
        received: Reception {
            bitrate: Some(40_000),
            ..reception
        },
        codec: Some("opus".into()),
        noise_frames: Some(NoiseFrames {
            frames: 500,
            late: 1,
            bursts: 20,
            stood_in: 2,
        }),
        people: vec![
            MeasuredPerson {
                identity: bob.to_string(),
                reception,
            },
            MeasuredPerson {
                identity: "a-bot-not-ours".into(),
                reception: Reception {
                    bitrate: Some(8_000),
                    ..reception
                },
            },
        ],
        ..MeasuredStats::default()
    }
}

/// When each [`ClientEvent::CallStatsChanged`] came, over `window`.
async fn stats_announced(
    events: &mut tokio::sync::broadcast::Receiver<ClientEvent>,
    window: Duration,
) -> Vec<tokio::time::Instant> {
    let mut at = Vec::new();
    let until = tokio::time::Instant::now() + window;
    while let Ok(event) = tokio::time::timeout_at(until, events.recv()).await {
        if event.unwrap() == ClientEvent::CallStatsChanged {
            at.push(tokio::time::Instant::now());
        }
    }
    at
}

async fn announced(events: &mut tokio::sync::broadcast::Receiver<ClientEvent>) -> bool {
    tokio::time::timeout(T, async {
        while events.recv().await.unwrap() != ClientEvent::CallStatsChanged {}
    })
    .await
    .is_ok()
}

async fn measured(c: &ClientHandle) -> bool {
    eventually(T, || async {
        c.call_stats().is_some_and(|s| s.round_trip.is_some())
    })
    .await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn how_a_call_is_doing_is_sampled_and_announced_when_it_changes(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.stats.now.lock().unwrap() = going_well(env.s.bob);
    let alice = device(&env, "alice", "alice", &engine).await;
    assert_eq!(alice.call_stats(), None, "no call, no stats");
    let lounge = voice_channel(&env, &alice).await;
    let mut events = alice.events();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(alice.call_stats().is_some(), "a call is up");

    assert!(measured(&alice).await, "sampled while the call is up");
    assert!(announced(&mut events).await);
    let stats = alice.call_stats().unwrap();
    let mine = going_well(env.s.bob);
    assert_eq!(
        stats,
        CallStats {
            round_trip: Some(ms(40)),
            sent_bitrate: Some(31_000),
            received: mine.received,
            codec: Some("opus".into()),
            noise_frames: mine.noise_frames,
            people: vec![PersonStats {
                user: env.s.bob,
                reception: mine.people[0].reception,
            }],
            ..CallStats::default()
        },
        "people are ours only, by user"
    );
    assert_eq!(stats.quality(), Some(CallQuality::Good));

    // Sampled again and again, but the same: nothing to announce.
    let mut events = alice.events();
    let before = engine.stats.samples.load(Ordering::SeqCst);
    assert!(stats_announced(&mut events, ms(2_500)).await.is_empty());
    assert!(
        engine.stats.samples.load(Ordering::SeqCst) >= before + 2,
        "still sampled"
    );

    engine.stats.now.lock().unwrap().round_trip = Some(ms(500));
    assert!(announced(&mut events).await, "a change is announced");
    let stats = alice.call_stats().unwrap();
    assert_eq!(stats.round_trip, Some(ms(500)));
    assert_eq!(stats.quality(), Some(CallQuality::Poor));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_calls_stats_are_announced_at_most_once_a_second(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.stats.climbing.store(true, Ordering::SeqCst);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    let mut events = alice.events();
    let at = stats_announced(&mut events, ms(3_500)).await;
    assert!(at.len() >= 2, "every sample differs: {}", at.len());
    assert!(at.len() <= 4, "but no more than one a second: {}", at.len());
    for pair in at.windows(2) {
        assert!(
            pair[1] - pair[0] >= ms(900),
            "{:?} apart",
            pair[1] - pair[0]
        );
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn sampling_stops_when_the_call_ends(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.stats.now.lock().unwrap() = going_well(env.s.bob);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let samples = || engine.stats.samples.load(Ordering::SeqCst);

    alice.join_voice(lounge).await.unwrap();
    assert!(measured(&alice).await);
    let mut events = alice.events();
    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    assert_eq!(alice.call_stats(), None, "no call, no stats");
    assert!(announced(&mut events).await, "and that's announced");
    let after = samples();
    tokio::time::sleep(ms(1_500)).await;
    assert_eq!(samples(), after, "not sampled after hanging up");

    // Nor after shutting down.
    alice.join_voice(lounge).await.unwrap();
    assert!(eventually(T, || async { samples() > after }).await);
    alice.shutdown().await;
    let after = samples();
    tokio::time::sleep(ms(1_500)).await;
    assert_eq!(samples(), after, "not sampled after shutting down");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_report_says_how_it_goes_and_names_no_one(pool: PgPool) {
    // A media server's address can carry an IP address, the room and the pass.
    const SECRET_URL: &str = "wss://203.0.113.7:7880/rtc?room=lounge-room&access_token=tok-in-url";
    let media = FakeMediaServer {
        url: Some(SECRET_URL),
        ..FakeMediaServer::default()
    };
    let (env, _) = env_with(pool, media).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    *engine.stats.now.lock().unwrap() = going_well(env.s.bob);
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.refresh_audio_devices().await;
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    let idle = alice.call_report();
    assert!(idle.contains("Call: Idle"), "{idle}");

    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(measured(&alice).await);
    let report = alice.call_report();
    eprintln!("{report}");

    for said in [
        "Call: Connected",
        "Quality: Good",
        "Round trip: 40 ms",
        "Jitter: 4 ms",
        "Packet loss: 0.2%",
        "Sending: 31 kbps",
        "Receiving: 40 kbps",
        "Codec: opus",
        "People heard: 1",
        "Microphone: USB Microphone",
        "Built-in Speakers",
        std::env::consts::OS,
        std::env::consts::ARCH,
    ] {
        assert!(report.contains(said), "says {said:?}:\n{report}");
    }
    let token = engine.call(0).unwrap().0;
    let lowercase = report.to_lowercase();
    for never in [
        token.as_str(),
        SECRET_URL,
        "203.0.113.7",
        "access_token",
        "tok-in-url",
        "lounge",
        &lounge.to_string(),
        &env.s.alice.to_string(),
        &env.s.bob.to_string(),
        "alice",
        "bob",
        "a-bot-not-ours",
    ] {
        assert!(
            !lowercase.contains(&never.to_lowercase()),
            "never {never:?}:\n{report}"
        );
    }
}

/// Waits for `event` among `c`'s events.
async fn told(events: &mut tokio::sync::broadcast::Receiver<ClientEvent>, event: ClientEvent) {
    let wait = async { while events.recv().await.unwrap() != event {} };
    tokio::time::timeout(T, wait).await.expect("announced");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn noise_suppression_is_strong_until_changed_kept_on_this_device_and_used_from_the_start(
    pool: PgPool,
) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, "alice", "alice", &engine).await;
    assert_eq!(alice.noise_suppression(), NoiseSuppression::Strong);
    assert_eq!(NoiseSuppression::default(), NoiseSuppression::Strong);
    assert_eq!(alice.noise_suppression_active(), None, "no call");

    let mut events = alice.events();
    alice.set_noise_suppression(NoiseSuppression::Standard);
    assert_eq!(
        alice.noise_suppression(),
        NoiseSuppression::Standard,
        "at once"
    );
    told(&mut events, ClientEvent::NoiseSuppressionChanged).await;
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(
        alice.noise_suppression(),
        NoiseSuppression::Standard,
        "remembered"
    );
    assert!(
        eventually(T, || async {
            alice.connection() == ConnectionState::Online
        })
        .await
    );
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(
        engine.calls.lock().unwrap()[0].controls,
        vec![CallControls {
            noise_suppression: NoiseSuppression::Standard,
            ..OPEN
        }],
        "the call starts with it"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn changing_noise_suppression_in_a_call_applies_live_and_shows_what_runs(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let mut events = alice.events();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.call(0).unwrap().1, OPEN, "strong from the start");
    assert_eq!(
        alice.noise_suppression_active(),
        None,
        "until the engine says"
    );

    engine.report(0, CallEvent::NoiseSuppression(NoiseSuppression::Strong));
    told(&mut events, ClientEvent::NoiseSuppressionChanged).await;
    assert_eq!(
        alice.noise_suppression_active(),
        Some(NoiseSuppression::Strong)
    );

    alice.set_noise_suppression(NoiseSuppression::Off);
    let off = CallControls {
        noise_suppression: NoiseSuppression::Off,
        ..OPEN
    };
    assert!(
        eventually(T, || async { engine.call(0).unwrap().1 == off }).await,
        "applied to the call"
    );
    engine.report(0, CallEvent::NoiseSuppression(NoiseSuppression::Off));
    assert!(
        eventually(T, || async {
            alice.noise_suppression_active() == Some(NoiseSuppression::Off)
        })
        .await
    );

    // Strong again, but this headset captures at 16 kHz: the engine falls back.
    alice.set_noise_suppression(NoiseSuppression::Strong);
    assert!(eventually(T, || async { engine.call(0).unwrap().1 == OPEN }).await);
    engine.report(0, CallEvent::NoiseSuppression(NoiseSuppression::Standard));
    assert!(
        eventually(T, || async {
            alice.noise_suppression_active() == Some(NoiseSuppression::Standard)
        })
        .await,
        "what runs, not what was asked for"
    );
    assert_eq!(alice.noise_suppression(), NoiseSuppression::Strong);
    assert_eq!(engine.placed(), 1, "all on the same call");

    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    assert_eq!(
        alice.noise_suppression_active(),
        None,
        "no call, nothing runs"
    );
}

/// Getting ready for a join (instant join, tier 0) gets the engine ready once however
/// often it's asked, and touches nothing of a call: no device opened or listed, no call
/// connected, nothing for the microphone to send. A join then uses it, and the call
/// that comes up lets it go; in voice, it isn't asked for again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn getting_ready_to_join_opens_nothing_and_the_call_lets_it_go(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;

    for _ in 0..5 {
        alice.prepare_voice().await;
    }
    assert_eq!(engine.prepared(), 1, "once, however often asked");
    assert_eq!(engine.warm(), 1, "held");
    assert_eq!(engine.attempts(), 0, "no call");
    assert_eq!(engine.listings(), 0, "no device touched");
    assert_eq!(alice.call_state(), CallState::Idle);

    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.prepared(), 1, "the join used what was ready");
    assert!(
        eventually(T, || async { engine.warm() == 0 }).await,
        "let go once the call is up: it holds what it needs"
    );
    alice.prepare_voice().await;
    assert_eq!(engine.prepared(), 1, "not while in voice");
    assert_eq!(engine.placed(), 1);
}

/// A hover while the call connects starts nothing more, and doesn't keep what the join
/// got ready past its connect.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_hover_while_connecting_starts_nothing(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.hold.store(true, Ordering::SeqCst);
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(eventually(T, || async { engine.attempts() == 1 }).await);
    assert_eq!(alice.call_state(), CallState::Connecting);
    let (prepared, listed) = (engine.prepared(), engine.listings());

    for _ in 0..3 {
        alice.prepare_voice().await;
    }
    assert_eq!(engine.prepared(), prepared, "nothing more got ready");
    assert_eq!(engine.listings(), listed, "nothing listed");

    engine.release();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(
        eventually(T, || async { engine.warm() == 0 }).await,
        "let go once the call is up, hover or not"
    );
}

/// A join gets ready and lists the devices while its request is on its way (tier 1);
/// the call then connects with that list, not another, and as it would have.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_join_lists_the_devices_while_its_request_is_on_its_way(pool: PgPool) {
    let (env, proxy, engine, alice, _bob) = held_back(pool).await;
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let lounge = voice_channel(&env, &alice).await;
    alice.refresh_audio_devices().await;
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    let listed_before = engine.listings();

    proxy.set_holding_downstream(true);
    let joining = join_soon(&alice, lounge);
    let ready = || async { engine.listings() == listed_before + 1 && engine.prepared() == 1 };
    assert!(eventually(T, ready).await, "ready while the answer is held");
    assert_eq!(engine.attempts(), 0, "no call before the answer");
    proxy.set_holding_downstream(false);
    joining.await.unwrap().unwrap();

    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(
        engine.listings(),
        listed_before + 1,
        "listed once for the join"
    );
    assert_eq!(
        engine.calls.lock().unwrap()[0].devices,
        vec![selection(Some("usb-1"), None)],
        "the picked microphone from the start"
    );
    assert!(eventually(T, || async { engine.warm() == 0 }).await);
}

/// The other order: the join's answer comes before its device listing is done. The call
/// waits for the listing, and comes up as it would have: a pick unplugged meanwhile
/// isn't asked for.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_join_answered_before_its_devices_are_listed_waits_for_the_list(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(Some("usb-1"), true));
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.refresh_audio_devices().await;
    alice
        .set_input_device(Some(&AudioDeviceId::new("usb-1")))
        .await
        .unwrap();
    let listed_before = engine.listings();
    engine.plug_quietly(laptop(None, true));

    engine.slow_listing.store(true, Ordering::SeqCst);
    alice.join_voice(lounge).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(engine.attempts(), 0, "waits for the devices");
    assert_eq!(alice.call_state(), CallState::Connecting);
    engine.finish_listing();

    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(
        engine.listings(),
        listed_before + 1,
        "listed once for the join"
    );
    assert_eq!(
        engine.calls.lock().unwrap()[0].devices,
        vec![selection(None, None)],
        "the unplugged microphone isn't asked for"
    );
    assert!(alice.audio_devices().input.missing);
}

/// A join that fails lets go of what was got ready for it, at once, and no call is
/// tried.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_join_that_fails_lets_go_of_what_it_got_ready(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.prepare_voice().await;
    assert_eq!(engine.warm(), 1);

    assert!(
        alice.join_voice(ChannelId::new()).await.is_err(),
        "no such room"
    );
    assert!(
        eventually(T, || async { engine.warm() == 0 }).await,
        "let go"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(engine.warm(), 0, "and nothing comes back by itself");
    assert_eq!(engine.attempts(), 0, "no call tried");

    // A failed join with nothing ready ahead lets go of what it got ready itself.
    let lounge = voice_channel(&env, &alice).await;
    assert!(alice.join_voice(ChannelId::new()).await.is_err());
    assert!(eventually(T, || async { engine.warm() == 0 }).await);
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
}
