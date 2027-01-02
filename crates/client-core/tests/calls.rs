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
//! same flow against a real LiveKit. Being moved and hosting others is `calls/hosted.rs`,
//! leaving by yourself once you're alone `calls/alone.rs`, and going direct
//! `calls/direct.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod alone;
mod aside;
mod ask;
mod direct;
mod expecting;
mod fresh_start;
mod hosted;
mod late_join;
mod one_call;
mod person_volume;
mod restart;
mod sounds;
#[path = "support/mod.rs"]
mod support;
mod thrown;

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{BACK_ONLINE, Env, PW, eventually};
use tokio::sync::Notify;
use url::Url;
use yapp_client_core::ask::pretend::PretendVoice;
use yapp_client_core::call::{
    Aside, AudioDevice, AudioDeviceId, AudioDeviceLists, BoxFuture, Call, CallControls, CallEnd,
    CallEngine, CallError, CallEvent, CallEvents, CallPath, CallQuality, CallQuiet, CallState,
    CallStats, ChosenDevice, Connected, DeviceConnection, DeviceKind, DeviceSelection, DirectWay,
    HeardConnection, HeardSpeaker, MeasuredPerson, MeasuredStats, MediaPass, MicrophoneState,
    NoiseFrames, OwnVoice, PersonDelay, PersonStats, PersonVolume, PersonVolumes, PlaysOn,
    Reception, ShutsTheRoom, SoundRoute, SoundToPlay, Speaker, VoiceDelays,
};
use yapp_client_core::{
    ClientConfig, ClientError, ClientEvent, ClientHandle, ConnectionState, NoiseFallback,
    NoiseSuppression, NoiseSuppressionState, VoiceChoice, VoiceInput,
};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium};
use yapp_protocol::http::MediaEngine;
use yapp_server::media::{Credential, MediaBackend, Occupant, Pass};

const T: Duration = support::PATIENCE;
const MEDIA_URL: &str = "wss://media.example.test";

/// The server's side: mints numbered passes, so a fresh one can be told from the last.
#[derive(Debug, Default)]
struct FakeMediaServer {
    minted: AtomicU32,
    /// Where the passes point; [`MEDIA_URL`] unless set.
    url: Mutex<Option<&'static str>>,
    /// Those it gave a pass to and hasn't taken out: in their rooms, as it sees it.
    present: Mutex<Vec<Occupant>>,
    /// While true, who is in a room isn't answered.
    slow: AtomicBool,
    /// Those questions waiting.
    waiting: AtomicU32,
}

/// The one connection `who` has to the media server.
fn connection(who: &Occupant) -> yapp_server::media::Connection {
    yapp_server::media::Connection(who.identity.clone())
}

impl MediaBackend for FakeMediaServer {
    fn engine(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn admit(&self, pass: &Pass) -> Credential {
        let who = Occupant::of(pass.user, pass.channel);
        let mut present = self.present.lock().unwrap();
        present.retain(|p| *p != who);
        present.push(who);
        let n = self.minted.fetch_add(1, Ordering::SeqCst) + 1;
        Credential {
            url: self.url.lock().unwrap().unwrap_or(MEDIA_URL).into(),
            token: format!("pass-{n}"),
        }
    }

    fn admit_speaker(&self, _: &yapp_server::media::SpeakerPass) -> Credential {
        unreachable!("no bot plays here")
    }

    fn occupants(
        &self,
    ) -> yapp_server::media::BoxFuture<'_, anyhow::Result<Vec<yapp_server::media::Present>>> {
        let present = self.present.lock().unwrap().clone();
        let present = present.into_iter().map(|who| yapp_server::media::Present {
            connection: connection(&who),
            who,
            may_send: None,
            only_sends: None,
            sends: Vec::new(),
        });
        let present = present.collect();
        Box::pin(async {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            while self.slow.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            Ok(present)
        })
    }

    fn restrict<'a>(
        &'a self,
        who: &'a Occupant,
        _: &'a yapp_server::media::MaySend,
    ) -> yapp_server::media::BoxFuture<'a, anyhow::Result<Option<yapp_server::media::Connection>>>
    {
        // Told of nobody there, the server takes whoever turns up for someone with an older pass,
        // and takes them out.
        let there = self.present.lock().unwrap().contains(who);
        Box::pin(async move { Ok(there.then(|| connection(who))) })
    }

    fn evict<'a>(
        &'a self,
        who: &'a Occupant,
    ) -> yapp_server::media::BoxFuture<'a, anyhow::Result<()>> {
        self.present.lock().unwrap().retain(|p| p != who);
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
    /// A sound of its own wasn't stopped when it was hung up.
    left_sounding: bool,
    /// Times it was asked to bring the microphone back.
    brought_back: u32,
    /// The soundboard's sounds it was given.
    sounds: Vec<SoundToPlay>,
    /// How loud it was told to play whom before it heard anyone.
    people: Vec<(String, PersonVolume)>,
    /// The same, and each change.
    volumes: Vec<(String, PersonVolume)>,
    /// What it was asked of direct connections, in order.
    direct: Vec<direct::Asked>,
    /// Whom it was told you talk aside to, and each change.
    asides: Vec<Aside>,
    /// Your microphone was to send, and the last it was told wasn't that you hold the key
    /// to talk aside: all may have heard you.
    was_open: bool,
    /// Whose talking aside it was told to play, and each change.
    hears_aside: Vec<HashSet<String>>,
    /// It was told to look whose voices don't come.
    looks_for_unheard: bool,
    events: CallEvents,
}

/// The app's side: connects every call at once (or refuses the next few), and records it.
/// It can also hold connects until released, fail to open the devices, and hang up
/// forever.
#[derive(Debug, Default)]
struct FakeEngine {
    calls: Arc<Mutex<Vec<Placed>>>,
    refuse: AtomicU32,
    /// How many passes are turned down.
    refuse_passes: AtomicU32,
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
    /// While set, switching the speakers fails the same way.
    stuck_speakers: Arc<AtomicBool>,
    /// While set, switches wait for [`FakeEngine::finish_switches`].
    slow_switches: Arc<AtomicBool>,
    switches_finish: Arc<Notify>,
    /// While set, nobody else is heard in calls.
    alone: AtomicBool,
    /// While set, a sound is still being read when its call is hung up.
    slow_sounds: Arc<AtomicBool>,
    /// What calls measure; see [`Stats`].
    stats: Arc<Stats>,
    /// While set, offers and answers for a direct connection aren't ready.
    slow_direct: Arc<AtomicBool>,
    /// Whether the other person is on their way into the room still.
    on_their_way: direct::OnTheirWay,
    /// Where it was told a call would be, and `None` for no call after all.
    expected: Mutex<Vec<Option<String>>>,
    /// Your voice in its calls.
    voice: PretendVoice,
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
        let plugged = self.plugged.lock().unwrap().clone();
        let unlistable = self.unlistable.load(Ordering::SeqCst);
        Box::pin(async move {
            if unlistable {
                return Err(CallError::Devices("the fake can't list today".into()));
            }
            Ok(plugged)
        })
    }

    fn expect_call(&self, url: Option<&str>) {
        let mut expected = self.expected.lock().unwrap();
        expected.push(url.map(str::to_owned));
    }

    fn connect(
        &self,
        pass: MediaPass,
        controls: CallControls,
        people: PersonVolumes,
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
            let one_of = |left: &AtomicU32| {
                left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            };
            if one_of(&self.refuse) {
                return Err(CallError::Connect("the fake refuses this one".into()));
            }
            if one_of(&self.refuse_passes) {
                return Err(CallError::PassRefused("the fake wants another".into()));
            }
            let people = people
                .into_iter()
                .map(|(user, volume)| (user.to_string(), volume));
            let people: Vec<_> = people.collect();
            let mut calls = self.calls.lock().unwrap();
            calls.push(Placed {
                pass,
                controls: vec![controls],
                was_open: controls.send,
                devices: vec![ids_of(&devices)],
                switches: Vec::new(),
                hung_up: false,
                left_sounding: false,
                brought_back: 0,
                sounds: Vec::new(),
                volumes: people.clone(),
                people,
                direct: Vec::new(),
                asides: Vec::new(),
                hears_aside: Vec::new(),
                looks_for_unheard: false,
                events,
            });
            let call: Box<dyn Call> = Box::new(FakeCall {
                calls: self.calls.clone(),
                index: calls.len() - 1,
                hang_up_forever: self.hang_up_forever.clone(),
                stuck_microphone: self.stuck_microphone.clone(),
                stuck_speakers: self.stuck_speakers.clone(),
                slow_switches: self.slow_switches.clone(),
                switches_finish: self.switches_finish.clone(),
                alone: self.alone.load(Ordering::SeqCst),
                slow_sounds: self.slow_sounds.clone(),
                stats: self.stats.clone(),
                slow_direct: self.slow_direct.clone(),
                on_their_way: self.on_their_way.clone(),
                voice: self.voice.clone(),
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
    stuck_speakers: Arc<AtomicBool>,
    slow_switches: Arc<AtomicBool>,
    switches_finish: Arc<Notify>,
    alone: bool,
    slow_sounds: Arc<AtomicBool>,
    stats: Arc<Stats>,
    slow_direct: Arc<AtomicBool>,
    on_their_way: direct::OnTheirWay,
    voice: PretendVoice,
}

impl Call for FakeCall {
    fn own_voice(&self) -> Option<Arc<dyn OwnVoice>> {
        Some(Arc::new(self.voice.clone()))
    }

    fn direct(&self) -> Option<Arc<dyn DirectWay>> {
        Some(Arc::new(direct::FakeDirect::of(self)))
    }

    fn apply(&self, controls: CallControls) {
        let placed = &mut self.calls.lock().unwrap()[self.index];
        placed.controls.push(controls);
        let held = placed.asides.last().is_some_and(|aside| aside.held);
        placed.was_open |= controls.send && !held;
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
        let stuck = match kind {
            DeviceKind::Input => &self.stuck_microphone,
            DeviceKind::Output => &self.stuck_speakers,
        }
        .load(Ordering::SeqCst);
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

    fn play_sound(&self, sound: SoundToPlay) -> BoxFuture<'static, Result<SoundRoute, CallError>> {
        self.calls.lock().unwrap()[self.index].sounds.push(sound);
        let route = match self.alone {
            true => SoundRoute::Speakers,
            false => SoundRoute::Call,
        };
        let slow = self.slow_sounds.load(Ordering::SeqCst);
        let (calls, index) = (self.calls.clone(), self.index);
        Box::pin(async move {
            while slow && !calls.lock().unwrap()[index].hung_up {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok(route)
        })
    }

    fn talk_aside(&self, aside: Aside) {
        self.calls.lock().unwrap()[self.index].asides.push(aside);
    }

    fn shuts_the_room(&self) -> ShutsTheRoom {
        let (calls, index) = (self.calls.clone(), self.index);
        Arc::new(move || {
            let asides = &mut calls.lock().unwrap()[index].asides;
            let before = asides.last().cloned().unwrap_or_default();
            asides.push(Aside {
                held: true,
                ..before
            });
        })
    }

    fn hear_asides(&self, of: HashSet<String>) {
        self.calls.lock().unwrap()[self.index].hears_aside.push(of);
    }

    fn look_for_unheard(&self, on: bool) {
        self.calls.lock().unwrap()[self.index].looks_for_unheard = on;
    }

    fn bring_microphone_back(&self) {
        self.calls.lock().unwrap()[self.index].brought_back += 1;
    }

    fn set_person_volume(&self, identity: &str, volume: PersonVolume) {
        self.calls.lock().unwrap()[self.index]
            .volumes
            .push((identity.to_owned(), volume));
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
        let mut calls = self.calls.lock().unwrap();
        let placed = &mut calls[self.index];
        placed.hung_up = true;
        placed.left_sounding = placed.sounds.iter().any(|s| !s.stop.is_stopped());
        drop(calls);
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

    /// How loud call `i` was told to play each person, in order.
    /// How loud call `i` was told to play whom before it heard anyone.
    fn people(&self, i: usize) -> Vec<(String, PersonVolume)> {
        let calls = self.calls.lock().unwrap();
        calls.get(i).map(|c| c.people.clone()).unwrap_or_default()
    }

    fn volumes(&self, i: usize) -> Vec<(String, PersonVolume)> {
        let calls = self.calls.lock().unwrap();
        calls.get(i).map(|c| c.volumes.clone()).unwrap_or_default()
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
        connection: DeviceConnection::Other,
        plays_on: PlaysOn::NotKnown,
    }
}

/// A laptop's own microphone and speakers (the system's defaults), with a USB
/// microphone and headphones plugged in, or not.
fn laptop(usb_mic: Option<&str>, headphones: bool) -> AudioDeviceLists {
    let mut inputs = vec![audio_device("mic-1", "Built-in Microphone", true)];
    if let Some(id) = usb_mic {
        inputs.push(audio_device(id, "USB Microphone", false));
    }
    let output = |id, name, is_default, plays_on| AudioDevice {
        plays_on,
        ..audio_device(id, name, is_default)
    };
    let speakers = PlaysOn::Speakers;
    let mut outputs = vec![output("spk-1", "Built-in Speakers", true, speakers)];
    if headphones {
        outputs.push(output("hp-1", "Headphones", false, PlaysOn::Headphones));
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
    even_voices: true,
    quieter_shares: true,
    voice_places: false,
};
const MUTED: CallControls = CallControls {
    send: false,
    deafened: false,
    noise_suppression: NoiseSuppression::Strong,
    even_voices: true,
    quieter_shares: true,
    voice_places: false,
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

/// The engine is what keeps to it: the media server isn't told.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_knows_how_much_the_server_lets_a_share_use(pool: PgPool) {
    let config = yapp_server::app::Config {
        media: Some(Arc::new(FakeMediaServer::default())),
        most_share_mbit: 12,
        ..support::server_config()
    };
    let env = Env::with_config(pool, config).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let most = engine.calls.lock().unwrap()[0].pass.share_max_kbps;
    assert_eq!(most, Some(12_000));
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
    signed_in(config, user).await
}

async fn signed_in(config: ClientConfig, user: &str) -> ClientHandle {
    let c = ClientHandle::login(config, user, PW, None).await.unwrap();
    let up = || async { c.connection() == ConnectionState::Online };
    assert!(eventually(T, up).await);
    c
}

async fn voice_channel(env: &Env, c: &ClientHandle) -> ChannelId {
    voice_channel_called(env, c, "lounge").await
}

async fn voice_channel_called(env: &Env, c: &ClientHandle, name: &str) -> ChannelId {
    c.create_channel(env.s.ws_a, name, ChannelKind::Public, ChannelMedium::Voice)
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

    alice.set_self_mute(true).await.unwrap();
    alice.set_self_deaf(true).await.unwrap();
    assert!(eventually(T, now(deaf)).await);
    alice.unmute_and_undeafen().await.unwrap();
    assert!(eventually(T, now(OPEN)).await, "both back at once");
    alice.set_self_deaf(true).await.unwrap();
    alice.undeafen_muted().await.unwrap();
    assert!(eventually(T, now(MUTED)).await, "hearing again, and muted");
    assert!(alice.voice_in(lounge)[0].self_mute, "for all to see");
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

/// While you record a voice message or listen to one, the call neither hears you nor,
/// while you record, plays; whatever you press meanwhile counts once it's over. Others see
/// none of it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_kept_quiet_is_quiet_whatever_you_press_and_then_as_you_chose(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let last = |call: usize| engine.calls.lock().unwrap()[call].controls.last().copied();
    let becomes = async |call: usize, want: CallControls| {
        eventually(T, || async { last(call) == Some(want) }).await
    };
    let silent = CallControls {
        deafened: true,
        ..MUTED
    };
    let sent_since = |from: usize| {
        let calls = engine.calls.lock().unwrap();
        calls[0].controls[from..].iter().any(|c| c.send)
    };

    let recording = alice.quiet_call(CallQuiet::Everything);
    assert!(becomes(0, silent).await);
    let from = engine.calls.lock().unwrap()[0].controls.len() - 1;
    let seat = alice.voice_in(lounge)[0];
    assert!(!seat.self_mute && !seat.self_deaf, "nobody sees it");
    assert_eq!(alice.voice_choice(), VoiceChoice::default());

    // Listening right after, with no gap between them; then muting and unmuting, and
    // push-to-talk.
    let playing = alice.quiet_call(CallQuiet::Microphone);
    drop(recording);
    assert!(becomes(0, MUTED).await, "you hear the call again");
    alice.set_self_mute(true).await.unwrap();
    alice.set_self_mute(false).await.unwrap();
    alice.set_voice_input(VoiceInput::PushToTalk).await.unwrap();
    alice.set_talking(true);
    alice.set_talking(false);
    alice.set_voice_input(VoiceInput::Open).await.unwrap();
    assert!(!sent_since(from), "never heard meanwhile");
    drop(playing);
    assert!(becomes(0, OPEN).await, "back as you had it");

    // Muted by yourself meanwhile, you stay muted; deafened, deafened.
    let recording = alice.quiet_call(CallQuiet::Everything);
    alice.set_self_deaf(true).await.unwrap();
    assert!(becomes(0, silent).await);
    drop(recording);
    alice.set_self_mute(true).await.unwrap();
    assert_eq!(last(0), Some(silent));
    alice.set_self_deaf(false).await.unwrap();
    assert!(becomes(0, MUTED).await);
    alice.set_self_mute(false).await.unwrap();
    assert!(becomes(0, OPEN).await);

    // Another room, muted there: it starts quiet, and ends muted.
    let recording = alice.quiet_call(CallQuiet::Everything);
    let studio = voice_channel_called(&env, &alice, "studio").await;
    alice.join_voice_muted(studio).await.unwrap();
    assert!(eventually(T, || async { engine.placed() == 2 }).await);
    drop(recording);
    assert!(becomes(1, MUTED).await);
    let calls = engine.calls.lock().unwrap();
    assert!(
        calls[1].controls.iter().all(|c| !c.send),
        "never heard there"
    );
    assert_eq!(calls[1].controls[0], silent, "from its first moment");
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

/// Nothing that was closed is open in the call that comes back, not for a moment.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_that_comes_back_opens_nothing(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let comes_back = async |n: usize, as_before: CallControls| {
        let was = || async { engine.call(n - 1).is_some_and(|(_, c, _)| c == as_before) };
        assert!(eventually(T, was).await);
        engine.report(n - 1, CallEvent::Ended(CallEnd::Lost));
        let again =
            || async { engine.placed() == n + 1 && alice.call_state() == CallState::Connected };
        assert!(eventually(T, again).await, "connected again");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let all = engine.calls.lock().unwrap()[n].controls.clone();
        assert!(all.iter().all(|c| *c == as_before), "{all:?}");
    };

    alice.set_self_deaf(true).await.unwrap();
    let deaf = CallControls {
        deafened: true,
        ..MUTED
    };
    comes_back(1, deaf).await;
    alice.unmute_and_undeafen().await.unwrap();

    // Push-to-talk, let go of; and pressed no more by the time it's back.
    alice.set_voice_input(VoiceInput::PushToTalk).await.unwrap();
    comes_back(2, MUTED).await;
    alice.set_talking(true);
    let open = || async { engine.call(2).is_some_and(|(_, c, _)| c == OPEN) };
    assert!(eventually(T, open).await);
    alice.set_talking(false);
    comes_back(3, MUTED).await;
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
async fn a_pass_that_is_refused_is_replaced(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.refuse_passes.store(2, Ordering::SeqCst);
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

/// A reconnect that ends without the microphone: the call goes on, and while nobody can
/// hear you, you never show as speaking.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_microphone_lost_in_a_call_is_said_and_can_be_brought_back(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let becomes = async |want| eventually(T, || async { alice.microphone_state() == want }).await;
    let speaks = async || eventually(T, || async { alice.is_speaking(env.s.alice) }).await;
    assert_eq!(alice.microphone_state(), MicrophoneState::InTheCall);
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(speaks().await);

    let mut events = alice.events();
    engine.report(0, CallEvent::Microphone(MicrophoneState::GettingBack));
    assert!(becomes(MicrophoneState::GettingBack).await);
    told(&mut events, ClientEvent::CallChanged).await;
    assert!(!alice.is_speaking(env.s.alice), "dark at once");
    engine.report(0, CallEvent::YouSpeaking(Some(0.75)));
    engine.report(0, CallEvent::Microphone(MicrophoneState::Lost));
    assert!(becomes(MicrophoneState::Lost).await);
    assert!(!alice.is_speaking(env.s.alice), "whatever the engine says");
    assert_eq!(alice.call_state(), CallState::Connected, "you still listen");

    alice.bring_microphone_back();
    let asked = || async { engine.calls.lock().unwrap()[0].brought_back == 1 };
    assert!(eventually(T, asked).await);
    engine.report(0, CallEvent::Microphone(MicrophoneState::InTheCall));
    assert!(becomes(MicrophoneState::InTheCall).await);
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(speaks().await, "heard again");

    // It goes with the call it was lost from.
    engine.report(0, CallEvent::Microphone(MicrophoneState::Lost));
    assert!(becomes(MicrophoneState::Lost).await);
    alice.leave_voice().await.unwrap();
    assert!(becomes(MicrophoneState::InTheCall).await);
    assert_eq!(engine.placed(), 1, "never connected anew for it");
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

/// The call goes on while our server is away, and so does your microphone: the app must
/// still show it, and muting and leaving work without the server.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_call_you_are_in_stays_known_while_the_server_is_away(pool: PgPool) {
    let (env, proxy, engine, alice, _bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);

    proxy.set_accepting(false);
    proxy.cut_all().await;
    let away = || async { alice.connection() != ConnectionState::Online && !alice.voice_known() };
    assert!(eventually(T, away).await);
    assert!(alice.mic_open(), "the call goes on");
    assert_eq!(alice.my_voice_channel(), Some(lounge));

    alice.set_self_mute(true).await.expect("kept, not an error");
    assert!(!alice.mic_open());
    assert_eq!(alice.my_voice_channel(), Some(lounge), "muted, still in it");

    let _ = alice.leave_voice().await;
    assert_eq!(alice.my_voice_channel(), None);
    let hung_up = || async { engine.call(0).unwrap().2 };
    assert!(eventually(T, hung_up).await, "the microphone stops at once");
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

/// Muted, she moves to another room and presses unmute while the join is on its way, and
/// the connection drops. Back again, she's still muted: it takes another press.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_unmute_pressed_before_the_connection_drops_isnt_sent_once_back(pool: PgPool) {
    let (env, proxy, engine, alice, bob) = held_back(pool).await;
    let lounge = voice_channel(&env, &alice).await;
    let studio = alice
        .create_channel(
            env.s.ws_a,
            "studio",
            ChannelKind::Public,
            ChannelMedium::Voice,
        )
        .await
        .unwrap();
    alice.join_voice_muted(lounge).await.unwrap();
    let muted_in = async |room| {
        let there = || async { seen_by(&bob, &alice, room) == Some((true, false)) };
        assert!(
            eventually(BACK_ONLINE, there).await,
            "{}",
            alice.voice_debug()
        );
    };
    muted_in(lounge).await;

    proxy.set_holding_downstream(true);
    let joining = join_soon(&alice, studio);
    muted_in(studio).await;
    alice.set_self_mute(false).await.unwrap();
    proxy.set_accepting(false);
    proxy.cut_all().await;
    let _ = joining.await.unwrap();
    let offline = || async { alice.connection() != ConnectionState::Online };
    assert!(eventually(T, offline).await);
    proxy.set_holding_downstream(false);
    proxy.set_accepting(true);

    let back = || async { alice.voice_known() && alice.voice_here() == Some(studio) };
    assert!(
        eventually(BACK_ONLINE, back).await,
        "{}",
        alice.voice_debug()
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(seen_by(&bob, &alice, studio), Some((true, false)));
    assert!(alice.voice_choice().self_mute);
    assert!(never_sent(&engine));
    alice.set_self_mute(false).await.unwrap();
    assert!(!alice.voice_choice().self_mute, "a press does it");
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
    // The hang-up would hold it up for good, so any end shows it was given up. How soon
    // isn't told apart: the cache is closed after it, which takes seconds on a busy disk.
    tokio::time::timeout(Duration::from_secs(60), alice.shutdown())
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

/// A call up on a laptop with headphones, and its engine.
async fn in_a_call_with_headphones(env: &Env) -> (ClientHandle, Arc<FakeEngine>) {
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(None, true));
    let alice = device(env, "alice", "alice", &engine).await;
    alice.refresh_audio_devices().await;
    let lounge = voice_channel(env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    (alice, engine)
}

/// As when a headset changes profile under the call and playout won't start again.
fn speakers_stopped() -> CallEvent {
    let stopped = Err("the speakers didn't start again".to_owned());
    CallEvent::DeviceRestarted(DeviceKind::Output, stopped)
}

const SPEAKERS_BACK: CallEvent = CallEvent::DeviceRestarted(DeviceKind::Output, Ok(()));

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_device_the_engine_couldnt_restart_is_shown_until_it_works_again(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (alice, engine) = in_a_call_with_headphones(&env).await;

    engine.report(0, speakers_stopped());
    let shown = || async { alice.audio_devices().output.restart_failed.is_some() };
    assert!(eventually(T, shown).await, "the app can say why");
    let now = alice.audio_devices();
    assert_eq!(now.output.switch_failed, None, "no switch failed");
    assert_eq!(now.input.restart_failed, None);
    assert_eq!(
        alice.call_state(),
        CallState::Connected,
        "the call stays up"
    );

    engine.report(0, SPEAKERS_BACK);
    let cleared = || async { alice.audio_devices().output.restart_failed.is_none() };
    assert!(eventually(T, cleared).await, "it works again");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failed_restart_stays_shown_when_the_speakers_are_switched(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (alice, engine) = in_a_call_with_headphones(&env).await;
    engine.report(0, speakers_stopped());
    let shown = || async { alice.audio_devices().output.restart_failed.is_some() };
    assert!(eventually(T, shown).await);

    // The switch works, but only names the device: playout is still down, and the
    // engine's next tries fail without another word.
    alice
        .set_output_device(Some(&AudioDeviceId::new("hp-1")))
        .await
        .unwrap();
    assert!(uses(&engine, 0, selection(None, Some("hp-1"))).await);
    alice.set_self_mute(true).await.unwrap();
    alice.set_self_mute(false).await.unwrap();
    let now = alice.audio_devices().output;
    assert_eq!(now.switch_failed, None, "the switch worked");
    assert!(now.restart_failed.is_some(), "and still nothing is heard");

    engine.report(0, SPEAKERS_BACK);
    let cleared = || async { alice.audio_devices().output.restart_failed.is_none() };
    assert!(eventually(T, cleared).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failed_switch_stays_shown_when_a_restart_works(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (alice, engine) = in_a_call_with_headphones(&env).await;
    engine.stuck_speakers.store(true, Ordering::SeqCst);
    alice
        .set_output_device(Some(&AudioDeviceId::new("hp-1")))
        .await
        .unwrap();
    let unswitched = || async { alice.audio_devices().output.switch_failed.is_some() };
    assert!(eventually(T, unswitched).await);

    engine.report(0, speakers_stopped());
    let shown = || async { alice.audio_devices().output.restart_failed.is_some() };
    assert!(eventually(T, shown).await);
    assert!(unswitched().await, "both are said");

    engine.report(0, SPEAKERS_BACK);
    let cleared = || async { alice.audio_devices().output.restart_failed.is_none() };
    assert!(eventually(T, cleared).await);
    assert!(unswitched().await, "the call is still not on the pick");

    // Hanging up forgets both.
    engine.report(0, speakers_stopped());
    assert!(eventually(T, shown).await);
    alice.leave_voice().await.unwrap();
    assert!(eventually(T, cleared).await);
    assert!(!unswitched().await);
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
        jitter_buffer: None,
    };
    MeasuredStats {
        round_trip: Some(ms(40)),
        server_round_trip: Some(ms(40)),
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
                voice: None,
                besides_voice: 0,
                reception,
            },
            MeasuredPerson {
                identity: "a-bot-not-ours".into(),
                voice: None,
                besides_voice: 0,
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
            server_round_trip: Some(ms(40)),
            sent_bitrate: Some(31_000),
            received: mine.received,
            codec: Some("opus".into()),
            noise_frames: mine.noise_frames,
            people: vec![PersonStats {
                user: env.s.bob,
                cut_off: false,
                missed: false,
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

/// The connection is gone and nothing says so: the engine finds out after some ten seconds. What
/// comes over it tells sooner, both that it's gone and that it's back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_nothing_comes_from_any_more_shows_at_once_and_so_does_its_return(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.stats.now.lock().unwrap() = going_well(env.s.bob);
    let comes = Arc::new(AtomicBool::new(true));
    let (stats, coming) = (engine.stats.clone(), comes.clone());
    let line = tokio::spawn(async move {
        loop {
            if coming.load(Ordering::SeqCst) {
                *stats.now.lock().unwrap().arrived.get_or_insert(0) += 1;
            }
            tokio::time::sleep(ms(100)).await;
        }
    });
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(measured(&alice).await);
    alice.set_self_mute(true).await.unwrap();
    let muted = || async { engine.call(0).is_some_and(|(_, c, _)| c == MUTED) };
    assert!(eventually(T, muted).await);

    comes.store(false, Ordering::SeqCst);
    let since = tokio::time::Instant::now();
    assert!(state_becomes(&alice, CallState::Reconnecting).await);
    let took = since.elapsed();
    assert!(took > ms(1_900) && took < ms(5_000), "said after {took:?}");
    let quality = alice.call_stats().unwrap().quality();
    assert_eq!(quality, Some(CallQuality::Poor));

    // The engine is on it by now, and isn't sure yet when sound is back.
    engine.report(0, CallEvent::Reconnecting);
    comes.store(true, Ordering::SeqCst);
    let since = tokio::time::Instant::now();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(since.elapsed() < ms(2_500), "{:?}", since.elapsed());
    assert!(muted().await, "still muted");
    assert_eq!(engine.placed(), 1, "the same call");
    line.abort();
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
        url: Mutex::new(Some(SECRET_URL)),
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
        "Path: not measured",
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
async fn everyone_is_equally_loud_until_turned_off_in_a_call_and_on_this_device(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(alice.even_voices(), "on by default");
    assert_eq!(engine.call(0).unwrap().1, OPEN, "from the start of a call");

    let mut events = alice.events();
    alice.set_even_voices(false);
    assert!(!alice.even_voices(), "at once");
    told(&mut events, ClientEvent::EvenVoicesChanged).await;
    let as_they_come = CallControls {
        even_voices: false,
        ..OPEN
    };
    assert!(
        eventually(T, || async { engine.call(0).unwrap().1 == as_they_come }).await,
        "applied to the call"
    );
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert!(!alice.even_voices(), "remembered");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn shares_get_quieter_while_people_talk_until_turned_off_in_a_call_and_on_this_device(
    pool: PgPool,
) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(alice.quieter_shares(), "on by default");
    assert_eq!(engine.call(0).unwrap().1, OPEN, "from the start of a call");

    let mut events = alice.events();
    alice.set_quieter_shares(false);
    assert!(!alice.quieter_shares(), "at once");
    told(&mut events, ClientEvent::QuieterSharesChanged).await;
    let as_loud_as_ever = CallControls {
        quieter_shares: false,
        ..OPEN
    };
    assert!(
        eventually(T, || async { engine.call(0).unwrap().1 == as_loud_as_ever }).await,
        "applied to the call"
    );
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert!(!alice.quieter_shares(), "remembered");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn voices_have_places_only_on_headphones_and_only_once_you_want_it(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    engine.plug_quietly(laptop(None, true));
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.refresh_audio_devices().await;
    let (speakers, headphones) = (AudioDeviceId::new("spk-1"), AudioDeviceId::new("hp-1"));
    alice.set_output_device(Some(&headphones)).await.unwrap();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(!alice.voice_places(), "off by default");
    assert_eq!(engine.call(0).unwrap().1, OPEN, "also on headphones");

    let places = async |want: bool, when: &str| {
        let wanted = CallControls {
            voice_places: want,
            ..OPEN
        };
        let applied = || async { engine.call(0).unwrap().1 == wanted };
        assert!(eventually(T, applied).await, "{when}: {want}");
    };
    let mut events = alice.events();
    alice.set_voice_places(true);
    assert!(alice.voice_places(), "at once");
    told(&mut events, ClientEvent::VoicePlacesChanged).await;
    places(true, "on headphones").await;
    alice.set_output_device(Some(&speakers)).await.unwrap();
    places(false, "the speakers picked").await;
    alice.set_output_device(Some(&headphones)).await.unwrap();
    places(true, "the headphones picked again").await;
    engine.plug(0, laptop(None, false));
    places(false, "the headphones pulled out").await;
    engine.plug(0, laptop(None, true));
    places(true, "plugged in again").await;
    let mut unsure = laptop(None, true);
    unsure.outputs[1].plays_on = PlaysOn::NotKnown;
    engine.plug(0, unsure);
    places(false, "the same output, and not known what it is").await;
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert!(alice.voice_places(), "remembered");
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

    engine.report(0, runs(NoiseSuppression::Strong, None));
    told(&mut events, ClientEvent::NoiseSuppressionChanged).await;
    assert_eq!(
        alice.noise_suppression_active(),
        Some(NoiseSuppression::Strong)
    );
    assert_eq!(fallback(&alice), None);

    alice.set_noise_suppression(NoiseSuppression::Off);
    let off = CallControls {
        noise_suppression: NoiseSuppression::Off,
        ..OPEN
    };
    assert!(
        eventually(T, || async { engine.call(0).unwrap().1 == off }).await,
        "applied to the call"
    );
    engine.report(0, runs(NoiseSuppression::Off, None));
    assert!(
        eventually(T, || async {
            alice.noise_suppression_active() == Some(NoiseSuppression::Off)
        })
        .await
    );

    // Strong again, but this headset captures at 16 kHz: the engine falls back.
    alice.set_noise_suppression(NoiseSuppression::Strong);
    assert!(eventually(T, || async { engine.call(0).unwrap().1 == OPEN }).await);
    engine.report(
        0,
        runs(
            NoiseSuppression::Standard,
            Some(NoiseFallback::LowRateMicrophone),
        ),
    );
    assert!(
        eventually(T, || async {
            alice.noise_suppression_active() == Some(NoiseSuppression::Standard)
        })
        .await,
        "what runs, not what was asked for"
    );
    assert_eq!(
        fallback(&alice),
        Some(NoiseFallback::LowRateMicrophone),
        "and why"
    );
    assert_eq!(alice.noise_suppression(), NoiseSuppression::Strong);
    assert_eq!(engine.placed(), 1, "all on the same call");

    // Another reason, the same lighter preset: news too, for the app's line.
    let mut events = alice.events();
    engine.report(
        0,
        runs(NoiseSuppression::Standard, Some(NoiseFallback::TooSlow)),
    );
    told(&mut events, ClientEvent::NoiseSuppressionChanged).await;
    assert_eq!(fallback(&alice), Some(NoiseFallback::TooSlow));
    // Tried again after its cool-down, and it keeps up now.
    engine.report(0, runs(NoiseSuppression::Strong, None));
    told(&mut events, ClientEvent::NoiseSuppressionChanged).await;
    assert_eq!(
        alice.noise_suppression_active(),
        Some(NoiseSuppression::Strong)
    );
    assert_eq!(fallback(&alice), None);
    engine.report(
        0,
        runs(NoiseSuppression::Standard, Some(NoiseFallback::TooSlow)),
    );

    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    assert_eq!(
        alice.noise_suppression_active(),
        None,
        "no call, nothing runs"
    );
    assert_eq!(alice.noise_suppression_state(), None, "nor falls back");

    // What the old call's engine still says after the hang-up is never heard: the next
    // call starts with nothing known, until its own engine says.
    engine.report(0, runs(NoiseSuppression::Off, None));
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.placed(), 2);
    assert_eq!(
        alice.noise_suppression_state(),
        None,
        "nothing from the old call"
    );
    engine.report(1, runs(NoiseSuppression::Strong, None));
    assert!(
        eventually(T, || async {
            alice.noise_suppression_state()
                == Some(NoiseSuppressionState {
                    running: NoiseSuppression::Strong,
                    fallback: None,
                })
        })
        .await
    );
}

/// Why `client`'s call runs something lighter than chosen, read with what runs.
fn fallback(client: &ClientHandle) -> Option<NoiseFallback> {
    client.noise_suppression_state().and_then(|s| s.fallback)
}

/// The engine says `running` runs, a fallback for `fallback` if that's given.
fn runs(running: NoiseSuppression, fallback: Option<NoiseFallback>) -> CallEvent {
    CallEvent::NoiseSuppression { running, fallback }
}

// Each person's delay (fast voice slice 2a, `voice.ping.v1`).

/// A server with a media service that sends round trips out `batch` after they come.
async fn env_with_pings(pool: PgPool, batch: Duration) -> Env {
    let config = yapp_server::app::Config {
        media: Some(Arc::new(FakeMediaServer::default())),
        voice_ping_batch: batch,
        ..support::server_config()
    };
    Env::with_config(pool, config).await
}

/// What a call through the media server measures: `round_trip` to it, and `buffer` in
/// the jitter buffer for `heard` (`None`: they're silent).
fn relayed(round_trip: u64, heard: yapp_domain::UserId, buffer: Option<u64>) -> MeasuredStats {
    MeasuredStats {
        round_trip: Some(ms(round_trip)),
        server_round_trip: Some(ms(round_trip)),
        path: Some(CallPath::Relay),
        people: vec![MeasuredPerson {
            identity: heard.to_string(),
            voice: None,
            besides_voice: 0,
            reception: Reception {
                jitter_buffer: buffer.map(ms),
                ..Reception::default()
            },
        }],
        ..MeasuredStats::default()
    }
}

/// `c`'s delay for `user` in its call, if it has one.
fn delay_for(c: &ClientHandle, user: yapp_domain::UserId) -> Option<PersonDelay> {
    c.voice_delays()?
        .people
        .into_iter()
        .find(|p| p.user == user)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn each_persons_delay_is_both_round_trips_and_the_buffer(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let (alice_engine, bob_engine) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    *alice_engine.stats.now.lock().unwrap() = relayed(40, env.s.bob, Some(30));
    *bob_engine.stats.now.lock().unwrap() = relayed(60, env.s.alice, Some(20));
    let alice = device(&env, "alice", "alice", &alice_engine).await;
    let bob = device(&env, "bob", "bob", &bob_engine).await;
    assert!(alice.server_has_voice_pings());
    assert_eq!(alice.voice_delays(), None, "no call, no delays");
    let lounge = voice_channel(&env, &alice).await;
    let mut events = alice.events();
    alice.join_voice(lounge).await.unwrap();
    bob.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(state_becomes(&bob, CallState::Connected).await);

    // 60 / 2 + 40 / 2 + 30: bob's half, alice's half, alice's buffer for him.
    let heard_bob = PersonDelay {
        user: env.s.bob,
        delay: Some(ms(80)),
        their_round_trip: Some(ms(60)),
        jitter_buffer: Some(ms(30)),
        mostly: None,
        cut_off: false,
        connection: None,
    };
    assert!(
        eventually(T, || async {
            delay_for(&alice, env.s.bob) == Some(heard_bob)
        })
        .await,
        "got {:?}",
        alice.voice_delays()
    );
    assert_eq!(
        alice.voice_delays().unwrap(),
        VoiceDelays {
            round_trip: Some(ms(40)),
            path: Some(CallPath::Relay),
            people: vec![heard_bob],
        },
        "only the others, and your own round trip"
    );
    told(&mut events, ClientEvent::VoiceDelaysChanged).await;
    assert!(
        eventually(T, || async {
            delay_for(&bob, env.s.alice).and_then(|p| p.delay) == Some(ms(70))
        })
        .await,
        "and the other way: 40 / 2 + 60 / 2 + 20"
    );

    // Bob goes quiet: there's nothing in the buffer to measure, so the last reading holds a while.
    *alice_engine.stats.now.lock().unwrap() = relayed(40, env.s.bob, None);
    let samples = alice_engine.stats.samples.load(Ordering::SeqCst);
    assert!(
        eventually(T, || async {
            alice_engine.stats.samples.load(Ordering::SeqCst) > samples + 1
        })
        .await
    );
    assert_eq!(delay_for(&alice, env.s.bob), Some(heard_bob));

    bob.leave_voice().await.unwrap();
    assert!(
        eventually(T, || async {
            alice.voice_delays().is_some_and(|d| d.people.is_empty())
        })
        .await,
        "someone who left drops out at once"
    );
    alice.leave_voice().await.unwrap();
    assert!(eventually(T, || async { alice.voice_delays().is_none() }).await);
}

/// What the media server says of someone's connection, and that nothing comes of their voice
/// any more, as long as either lasts.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someones_bad_connection_is_known_and_that_they_are_gone(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let bob = env.client("bob").await;
    support::back_online(&[&bob]).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    bob.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let bobs = || delay_for(&alice, env.s.bob).map(|p| (p.connection, p.cut_off));
    assert!(eventually(T, || async { bobs() == Some((None, false)) }).await);

    let mut events = alice.events();
    let said = |identity: String, quality| HeardConnection { identity, quality };
    let theirs = vec![
        said("a-bot-not-ours".into(), CallQuality::Good),
        said(env.s.bob.to_string(), CallQuality::Poor),
    ];
    engine.report(0, CallEvent::Connections(theirs));
    told(&mut events, ClientEvent::VoiceDelaysChanged).await;
    assert_eq!(bobs(), Some((Some(CallQuality::Poor), false)));

    // More and more comes, and nothing of his voice.
    let mut sample = relayed(40, env.s.bob, None);
    sample.people[0].voice = Some(7);
    let arrived = Cell::new(0);
    let more_comes = || {
        arrived.set(arrived.get() + 1);
        let arrived = Some(arrived.get());
        *engine.stats.now.lock().unwrap() = MeasuredStats {
            arrived,
            ..sample.clone()
        };
    };
    let gone = eventually(T, || async {
        more_comes();
        bobs() == Some((None, true))
    });
    assert!(gone.await, "{:?}", bobs());
    sample.people[0].voice = Some(8);
    *engine.stats.now.lock().unwrap() = sample;
    assert!(eventually(T, || async { bobs() == Some((None, false)) }).await);
}

/// The media server tells only what changed: what it said before has to be there still, and so
/// that someone was just gone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someones_bad_connection_is_still_known_once_our_server_is_back(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = device_via(&env, origin, "alice", "alice", &engine).await;
    let bob = env.client("bob").await;
    support::back_online(&[&bob]).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    bob.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let identity = env.s.bob.to_string();
    let quality = CallQuality::Poor;
    let theirs = vec![HeardConnection { identity, quality }];
    engine.report(0, CallEvent::Connections(theirs));
    let poor = || async {
        let bobs = delay_for(&alice, env.s.bob);
        bobs.and_then(|bob| bob.connection) == Some(quality)
    };
    assert!(eventually(T, poor).await);

    support::cut_off(&proxy, &alice).await;
    let nobody = || async { delay_for(&alice, env.s.bob).is_none() };
    assert!(eventually(T, nobody).await, "nobody is known meanwhile");
    proxy.set_accepting(true);
    assert!(eventually(BACK_ONLINE, poor).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_round_trip_is_reported_only_while_a_call_is_up(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.stats.now.lock().unwrap() = relayed(40, env.s.bob, Some(30));
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let reports = || {
        env.state
            .counted(yapp_protocol::http::RateLimitKind::VoicePings, env.s.alice)
    };
    tokio::time::sleep(ms(1_500)).await;
    assert_eq!(reports(), 0, "nothing before a call");

    alice.join_voice(lounge).await.unwrap();
    assert!(
        eventually(T, || async { reports() == 1 }).await,
        "reported once a round trip was measured"
    );
    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    tokio::time::sleep(ms(6_000)).await;
    assert_eq!(reports(), 1, "the reports ended with the call");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn others_figures_count_only_for_your_own_call_and_only_in_range(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let engine = Arc::new(FakeEngine::default());
    // No round trip measured: this device reports nothing of its own.
    *engine.stats.now.lock().unwrap() = MeasuredStats {
        people: relayed(0, env.s.bob, Some(30)).people,
        ..MeasuredStats::default()
    };
    let alice = device(&env, "alice", "alice", &engine).await;
    let bob = env.client("bob").await;
    assert!(eventually(T, || async { bob.connection() == ConnectionState::Online }).await);
    let lounge = voice_channel(&env, &alice).await;
    let den = alice
        .create_channel(env.s.ws_a, "den", ChannelKind::Public, ChannelMedium::Voice)
        .await
        .unwrap();
    alice.join_voice(lounge).await.unwrap();
    bob.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(
        eventually(T, || async { delay_for(&alice, env.s.bob).is_some() }).await,
        "bob shows, without figures yet"
    );

    let pings = |channel_id, rtt_ms| yapp_protocol::gateway::ServerFrame::VoicePings {
        channel_id,
        pings: vec![yapp_protocol::ping::VoicePingDto {
            user_id: env.s.bob,
            rtt_ms,
        }],
    };
    env.hub.send_to_user(env.s.alice, &pings(den, 100));
    env.hub.send_to_user(env.s.alice, &pings(lounge, 4_000_000));
    assert!(
        eventually(T, || async {
            delay_for(&alice, env.s.bob).and_then(|p| p.their_round_trip)
                == Some(Duration::from_secs(5))
        })
        .await,
        "another room's figure is ignored, and one out of range is held to 5 s: {:?}",
        alice.voice_delays()
    );
    assert_eq!(
        delay_for(&alice, env.s.bob).unwrap().delay,
        None,
        "without your own round trip, no delay"
    );
    let reports = env
        .state
        .counted(yapp_protocol::http::RateLimitKind::VoicePings, env.s.alice);
    assert_eq!(reports, 0, "nothing to report without a round trip");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_round_trip_is_reported_while_the_call_reconnects(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.stats.now.lock().unwrap() = relayed(40, env.s.bob, Some(30));
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let reports = || {
        env.state
            .counted(yapp_protocol::http::RateLimitKind::VoicePings, env.s.alice)
    };
    alice.join_voice(lounge).await.unwrap();
    assert!(eventually(T, || async { reports() == 1 }).await);
    engine.report(0, CallEvent::Reconnecting);
    assert!(state_becomes(&alice, CallState::Reconnecting).await);
    tokio::time::sleep(ms(6_500)).await;
    assert_eq!(reports(), 1, "a stale round trip isn't reported");
    engine.report(0, CallEvent::Reconnected);
    assert!(
        eventually(T, || async { reports() == 2 }).await,
        "back to reporting once connected"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn figures_go_with_the_call_and_with_whoever_leaves(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.stats.now.lock().unwrap() = relayed(40, env.s.bob, Some(30));
    let alice = device(&env, "alice", "alice", &engine).await;
    let bob = env.client("bob").await;
    assert!(eventually(T, || async { bob.connection() == ConnectionState::Online }).await);
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    bob.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let pings = |rtt_ms| yapp_protocol::gateway::ServerFrame::VoicePings {
        channel_id: lounge,
        pings: vec![yapp_protocol::ping::VoicePingDto {
            user_id: env.s.bob,
            rtt_ms,
        }],
    };
    // Of someone she doesn't have there yet, a figure says nothing.
    let both = || async { alice.voice_in(lounge).len() == 2 };
    assert!(eventually(T, both).await);
    env.hub.send_to_user(env.s.alice, &pings(60));
    assert!(
        eventually(T, || async {
            delay_for(&alice, env.s.bob).and_then(|p| p.delay) == Some(ms(80))
        })
        .await
    );

    // Bob leaves and comes back: his old figure and buffer aren't his any more.
    bob.leave_voice().await.unwrap();
    assert!(eventually(T, || async { delay_for(&alice, env.s.bob).is_none() }).await);
    *engine.stats.now.lock().unwrap() = relayed(40, env.s.bob, None);
    bob.join_voice(lounge).await.unwrap();
    assert!(eventually(T, || async { delay_for(&alice, env.s.bob).is_some() }).await);
    tokio::time::sleep(ms(1_500)).await;
    assert_eq!(
        delay_for(&alice, env.s.bob),
        Some(PersonDelay {
            user: env.s.bob,
            delay: None,
            their_round_trip: None,
            jitter_buffer: None,
            mostly: None,
            cut_off: false,
            connection: None,
        }),
        "a rejoiner starts without figures"
    );

    // Seated again, but no call up yet: a frame now isn't kept for the call to come.
    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    engine.hold.store(true, Ordering::SeqCst);
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connecting).await);
    env.hub.send_to_user(env.s.alice, &pings(70));
    tokio::time::sleep(ms(300)).await;
    engine.release();
    assert!(state_becomes(&alice, CallState::Connected).await);
    tokio::time::sleep(ms(300)).await;
    assert_eq!(
        delay_for(&alice, env.s.bob).and_then(|p| p.their_round_trip),
        None,
        "nothing kept from before this call"
    );
}
