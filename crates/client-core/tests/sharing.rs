//! Screen sharing rides on the call (M2b slice 2): you share into the call this device
//! holds, the server shows others that you share for as long as the call carries it, and
//! the share stops when you stop it, leave, move, lose the call or close the window.
//! Others' shares are received only once watched, and their frames reach the UI one
//! waiting frame at a time. Your own share is drawn for you from what is captured, only
//! while the app shows it.
//!
//! Both ends of the media server are fakes, as in tests/calls.rs: [`FakeMediaServer`]
//! mints passes, and [`FakeEngine`] records what client-core asks of each call.
//! crates/media-livekit's tests carry real shares through a real LiveKit.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

mod company;
mod only_sound;
mod sound;
mod switching;
mod two;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, back_online, cut_off, eventually, gone_offline};
use tokio::sync::oneshot;
use url::Url;
use yapp_client_core::call::{
    AppInShare, ArrangedRooms, ArrangedTile, AudioDeviceLists, BoxFuture, Call, CallControls,
    CallEnd, CallEngine, CallError, CallEvent, CallEvents, CallState, CaptureEnd, ChatPlace,
    Connected, DeviceKind, DeviceSelection, MeasuredStats, MediaPass, OnlySoundSupport,
    OwnShareSound, PersonVolumes, Picture, PreviewSize, ProgramSound, ScreenShare, ShareError,
    ShareFrame, ShareFrames, ShareId, SharePicking, ShareSoundState, ShareSource, ShareStarted,
    ShareStop, ShareSupport, ShareTarget, ShareVolume, SoundOf, TileKind,
};
use yapp_client_core::{ClientConfig, ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Role, Standing, UserId};
use yapp_protocol::http::MediaEngine;
use yapp_protocol::share::{ShareKind, ShareSlot};
use yapp_server::media::{Credential, MediaBackend, Occupant, Pass};

const T: Duration = support::PATIENCE;
/// A device is online again after an outage.
const BACK: Duration = Duration::from_secs(35);
const WINDOW: ShareTarget = ShareTarget::Window(7);
/// How long the next share waits for the server to take the last one back.
const TAKE_BACK: Duration = Duration::from_secs(5);

/// Remembers whom it gave a pass and hasn't taken out: they're in their rooms.
#[derive(Debug, Default)]
struct FakeMediaServer {
    present: Mutex<Vec<Occupant>>,
    /// While true, it says that nobody is in any room, as when it has just started too.
    empty: AtomicBool,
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
        (self.present.lock().unwrap()).push(Occupant::of(pass.user, pass.channel));
        Credential {
            url: "wss://media.example.test".into(),
            token: format!("pass-for-{}", pass.user),
        }
    }

    fn admit_speaker(&self, _: &yapp_server::media::SpeakerPass) -> Credential {
        unreachable!("no bot plays here")
    }

    fn occupants(
        &self,
    ) -> yapp_server::media::BoxFuture<'_, anyhow::Result<Vec<yapp_server::media::Present>>> {
        let there = match self.empty.load(Ordering::SeqCst) {
            true => Vec::new(),
            false => self.present.lock().unwrap().clone(),
        };
        let there = there.into_iter().map(|who| yapp_server::media::Present {
            connection: connection(&who),
            who,
            may_send: None,
            only_sends: None,
            sends: Vec::new(),
        });
        let there = there.collect();
        Box::pin(async { Ok(there) })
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

/// What client-core asked of one call.
#[derive(Debug, Default)]
struct Placed {
    /// Each share started, in order, and those started as a second one.
    shared: Vec<ShareTarget>,
    seconds: Vec<ShareTarget>,
    /// Each time the share there was to show something else, without this app's own windows or
    /// not.
    switched: Vec<(ShareSlot, ShareTarget, bool)>,
    /// Whether each was to be without this app's own windows.
    hidden_from: Vec<bool>,
    /// Times sharing was stopped, and a second share.
    stops: u32,
    second_stops: u32,
    /// Each time its sound was asked for, or stopped.
    sounds: Vec<bool>,
    /// Each time it was told that you may not speak in it, or that you may again.
    held_back: Vec<bool>,
    /// The shares it receives now, by identity.
    watching: HashMap<(String, ShareSlot), ShareFrames>,
    /// Each volume set for a sharer, in percent, and whether before their share was
    /// received.
    volumes: Vec<(String, u8, bool)>,
    /// Whose sound it plays that they share without a picture, and how loud, each time that
    /// changed.
    listened: Vec<Option<(String, u8)>>,
    /// Each program whose sound it was asked to send, and each time to stop (`None`).
    programs: Vec<Option<u64>>,
    /// Where your own shares are drawn, and how big, while the app shows them.
    previews: [Option<(PreviewSize, ShareFrames)>; 2],
    /// Each time how many lines of yours somebody can use.
    up_to: Vec<u32>,
    hung_up: bool,
    /// The call was last told to send no sound.
    muted: bool,
    /// Times it was told to send your microphone's sound after it hadn't.
    opened: u32,
    events: Option<CallEvents>,
}

/// Connects every call at once and records what each is asked; while `refuse_shares` is
/// set, a share fails to start as when the window is already gone, and while
/// `cancel_shares` is, as when the person closes the system's picker without a choice.
/// While `shares_show_us` is set, what it captures includes the app's own windows. It
/// lists one window and one screen to share.
#[derive(Debug, Default)]
struct FakeEngine {
    calls: Arc<Mutex<Vec<Placed>>>,
    /// Each time it was said whether the graphics chip may encode shares.
    on_chip: Arc<Mutex<Vec<bool>>>,
    refuse_shares: Arc<AtomicBool>,
    cancel_shares: Arc<AtomicBool>,
    shares_show_us: Arc<AtomicBool>,
    /// What a share's sound is of, if it can have any.
    sound_of: Arc<Mutex<Option<SoundOf>>>,
    /// The next share to be stopped is over once this says so.
    stopping: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    /// The next call is connected once this says so.
    connecting: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    /// The next call to be hung up is over once this says so.
    hanging_up: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    /// Why the sound of one program can't be shared here, if it can't.
    no_programs: Arc<Mutex<Option<String>>>,
    /// Times it was asked which programs play.
    looked: Arc<AtomicU32>,
}

fn fake_programs() -> Vec<ProgramSound> {
    vec![
        ProgramSound::new(7, "Player"),
        ProgramSound::new(8, "Browser"),
    ]
}

fn fake_sources() -> Vec<ShareSource> {
    vec![
        ShareSource {
            target: ShareTarget::Window(7),
            title: "Notes".into(),
        },
        ShareSource {
            target: ShareTarget::Screen(1),
            title: "Screen 1".into(),
        },
    ]
}

impl CallEngine for FakeEngine {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        Box::pin(async { Ok(AudioDeviceLists::default()) })
    }

    fn share_support(&self) -> ShareSupport {
        ShareSupport {
            picking: SharePicking::List,
            system_audio: false,
            picker_closes: true,
            leaves_app_out: false,
        }
    }

    fn can_share_on_chip(&self) -> bool {
        true
    }

    fn shares_on_chip(&self, on: bool) {
        self.on_chip.lock().unwrap().push(on);
    }

    fn share_sources(&self) -> BoxFuture<'_, Result<Vec<ShareSource>, CallError>> {
        Box::pin(async { Ok(fake_sources()) })
    }

    fn only_sound_support(&self) -> OnlySoundSupport {
        match self.no_programs.lock().unwrap().clone() {
            Some(why) => OnlySoundSupport::NotHere(why),
            None => OnlySoundSupport::Here,
        }
    }

    fn program_sounds(&self) -> BoxFuture<'_, Result<Vec<ProgramSound>, CallError>> {
        self.looked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(fake_programs()) })
    }

    fn connect(
        &self,
        _: MediaPass,
        _: CallControls,
        _: PersonVolumes,
        _: DeviceSelection,
        events: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>> {
        Box::pin(async move {
            said(&self.connecting).await;
            let mut calls = self.calls.lock().unwrap();
            calls.push(Placed {
                events: Some(events),
                ..Placed::default()
            });
            Ok(Connected {
                call: Box::new(FakeCall {
                    calls: self.calls.clone(),
                    index: calls.len() - 1,
                    refuse_shares: self.refuse_shares.clone(),
                    cancel_shares: self.cancel_shares.clone(),
                    shares_show_us: self.shares_show_us.clone(),
                    sound_of: self.sound_of.clone(),
                    stopping: self.stopping.clone(),
                    hanging_up: self.hanging_up.clone(),
                }),
                input: Ok(()),
                output: Ok(()),
            })
        })
    }
}

struct FakeCall {
    calls: Arc<Mutex<Vec<Placed>>>,
    index: usize,
    refuse_shares: Arc<AtomicBool>,
    cancel_shares: Arc<AtomicBool>,
    shares_show_us: Arc<AtomicBool>,
    sound_of: Arc<Mutex<Option<SoundOf>>>,
    stopping: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    hanging_up: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
}

/// Returns once `word` says so, if there is one to wait for.
fn said(word: &Mutex<Option<oneshot::Receiver<()>>>) -> impl Future<Output = ()> + Send + use<> {
    let word = word.lock().unwrap().take();
    async move {
        if let Some(word) = word {
            let _ = word.await;
        }
    }
}

impl FakeCall {
    fn with<R>(&self, f: impl FnOnce(&mut Placed) -> R) -> R {
        f(&mut self.calls.lock().unwrap()[self.index])
    }
}

impl Call for FakeCall {
    fn share_up_to(&self, lines: u32) {
        self.with(|c| c.up_to.push(lines));
    }

    fn apply(&self, controls: CallControls) {
        self.with(|c| {
            c.opened += u32::from(c.muted && controls.send);
            c.muted = !controls.send;
        });
    }

    fn use_device(
        &self,
        _: DeviceKind,
        _: Option<yapp_client_core::call::ChosenDevice>,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        Box::pin(async { Ok(()) })
    }

    fn stats(&self) -> BoxFuture<'static, Result<MeasuredStats, CallError>> {
        Box::pin(async { Ok(MeasuredStats::default()) })
    }

    fn hang_up(self: Box<Self>) -> BoxFuture<'static, ()> {
        self.with(|c| c.hung_up = true);
        Box::pin(said(&self.hanging_up))
    }

    fn share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
        hide_app: bool,
    ) -> BoxFuture<'static, Result<ShareStarted, CallError>> {
        let refused = self.refuse_shares.load(Ordering::SeqCst);
        let cancelled = self.cancel_shares.load(Ordering::SeqCst);
        let shows_this_app = self.shares_show_us.load(Ordering::SeqCst);
        let sound = self.sound_of.lock().unwrap().clone();
        if !refused && !cancelled {
            self.with(|c| c.hidden_from.push(hide_app));
            self.with(|c| match slot {
                ShareSlot::First => c.shared.push(target),
                ShareSlot::Second => c.seconds.push(target),
            });
        }
        Box::pin(async move {
            if refused {
                return Err(CallError::Share("that window is gone".into()));
            }
            if cancelled {
                return Err(CallError::ShareCancelled);
            }
            Ok(ShareStarted {
                shows_this_app,
                leaves_app_out: hide_app,
                may_show_new_windows: false,
                sound,
            })
        })
    }

    fn switch_share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
        hide_app: bool,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        self.with(|c| c.switched.push((slot, target, hide_app)));
        let refused = self.refuse_shares.load(Ordering::SeqCst);
        let cancelled = self.cancel_shares.load(Ordering::SeqCst);
        Box::pin(async move {
            match (refused, cancelled) {
                (true, _) => Err(CallError::Share("that window is gone".into())),
                (_, true) => Err(CallError::ShareCancelled),
                _ => Ok(()),
            }
        })
    }

    fn stop_sharing(&self, slot: ShareSlot) -> BoxFuture<'static, ()> {
        self.with(|c| match slot {
            ShareSlot::First => c.stops += 1,
            ShareSlot::Second => c.second_stops += 1,
        });
        Box::pin(said(&self.stopping))
    }

    fn share_sound(&self, on: bool, _: u64) {
        self.with(|c| c.sounds.push(on));
    }

    fn hold_back(&self, held: bool) {
        self.with(|c| c.held_back.push(held));
    }

    fn watch(&self, identity: &str, slot: ShareSlot, frames: ShareFrames) {
        self.with(|c| c.watching.insert((identity.to_owned(), slot), frames));
    }

    fn unwatch(&self, identity: &str, slot: ShareSlot) {
        self.with(|c| c.watching.remove(&(identity.to_owned(), slot)));
    }

    fn set_share_volume(&self, identity: &str, volume: ShareVolume) {
        self.with(|c| {
            let first = (identity.to_owned(), ShareSlot::First);
            let before = !c.watching.contains_key(&first);
            c.volumes
                .push((identity.to_owned(), volume.percent(), before));
        });
    }

    fn preview(&self, slot: ShareSlot, preview: Option<(PreviewSize, ShareFrames)>) {
        self.with(|c| c.previews[slot.index()] = preview);
    }

    fn listen(&self, to: Option<(&str, ShareVolume)>) {
        let to = to.map(|(who, volume)| (who.to_owned(), volume.percent()));
        self.with(|c| c.listened.push(to));
    }

    fn share_only_sound(&self, id: u64) -> BoxFuture<'static, Result<(), CallError>> {
        self.with(|c| c.programs.push(Some(id)));
        Box::pin(async { Ok(()) })
    }

    fn stop_only_sound(&self) {
        self.with(|c| c.programs.push(None));
    }
}

impl FakeEngine {
    fn placed(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    /// The next call takes until the sender says so to connect.
    fn hold_connecting(&self) -> oneshot::Sender<()> {
        let (go, held) = oneshot::channel();
        *self.connecting.lock().unwrap() = Some(held);
        go
    }

    async fn comes_to_connect(&self) -> bool {
        eventually(T, || async { self.connecting.lock().unwrap().is_none() }).await
    }

    /// The next call to be hung up takes until the sender says so.
    fn hold_hanging_up(&self) -> oneshot::Sender<()> {
        let (go, held) = oneshot::channel();
        *self.hanging_up.lock().unwrap() = Some(held);
        go
    }

    async fn comes_to_hang_up(&self) -> bool {
        eventually(T, || async { self.hanging_up.lock().unwrap().is_none() }).await
    }

    fn with<R>(&self, i: usize, f: impl FnOnce(&Placed) -> R) -> R {
        f(&self.calls.lock().unwrap()[i])
    }

    fn sounds(&self) -> Vec<bool> {
        self.with(0, |c| c.sounds.clone())
    }

    fn report(&self, i: usize, event: CallEvent) {
        self.with(i, |c| c.events.as_ref().unwrap().send(event));
    }

    /// Call `i` receives the share `of` now.
    fn watches(&self, i: usize, of: impl Into<ShareId>) -> bool {
        let of = of.into();
        let of = (of.user.to_string(), of.slot);
        self.with(i, |c| c.watching.contains_key(&of))
    }

    /// How loud its first call was last told to play `user`'s shares, in percent.
    fn plays(&self, user: UserId) -> Option<u8> {
        let user = user.to_string();
        self.with(0, |c| {
            let last = c.volumes.iter().rfind(|(who, ..)| *who == user);
            last.map(|(_, percent, _)| *percent)
        })
    }

    async fn comes_to_play(&self, user: UserId, percent: u8) -> bool {
        eventually(T, || async { self.plays(user) == Some(percent) }).await
    }

    /// How big call `i` draws your own share for you now, if at all.
    fn previews(&self, i: usize) -> Option<PreviewSize> {
        self.with(i, |c| c.previews[0].as_ref().map(|(size, _)| *size))
    }

    /// Hand the app a captured frame `width` wide of your own share, as the engine would
    /// while it is drawn; nowhere if it isn't.
    fn send_own_frame(&self, i: usize, width: u32) {
        let frames = self.with(i, |c| c.previews[0].as_ref().map(|(_, f)| f.clone()));
        if let Some(frames) = frames {
            frames.send(ShareFrame {
                width,
                height: 2,
                picture: Picture::Bgra(Arc::from(vec![0u8; width as usize * 8])),
            });
        }
    }

    /// Send a frame `width` wide of `user`'s share, as the engine would on receiving it.
    fn send_frame(&self, i: usize, user: UserId, width: u32) {
        let first = (user.to_string(), ShareSlot::First);
        let frames = self.with(i, |c| c.watching.get(&first).cloned());
        frames.expect("watched").send(ShareFrame {
            width,
            height: 2,
            picture: Picture::Bgra(Arc::from(vec![0u8; width as usize * 8])),
        });
    }
}

fn config(media: &Arc<FakeMediaServer>) -> yapp_server::app::Config {
    yapp_server::app::Config {
        media: Some(media.clone()),
        // Seats can be taken back for longer than coming back may take here ([`BACK`]).
        voice_reclaim: Duration::from_secs(60),
        ..support::server_config()
    }
}

async fn env(pool: PgPool) -> Env {
    Env::with_config(pool, config(&Arc::default())).await
}

/// `user` signed in on a device called `device`, through `origin`, whose calls go to
/// `engine`.
async fn device(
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
    let c = ClientHandle::login(config, user, support::PW, None)
        .await
        .unwrap();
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

/// Join `lounge` once `c` can see it (a new channel reaches others' devices a moment
/// later), and wait for the call.
async fn join(c: &ClientHandle, lounge: ChannelId) {
    let joined = || async { c.join_voice(lounge).await.is_ok() };
    assert!(eventually(T, joined).await, "joined");
    let up = || async { c.call_state() == CallState::Connected };
    assert!(eventually(T, up).await, "the call is up");
}

/// Lets everything that can run now run, with the clock stopped (`tokio::time::pause`), until
/// `check` holds; false if it never does. This task stays ready, so the clock never moves on by
/// itself.
async fn settles(check: impl Fn() -> bool) -> bool {
    for _ in 0..10_000 {
        if check() {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

/// What `c` shows `user` sharing in `lounge`.
fn shown(c: &ClientHandle, lounge: ChannelId, user: UserId) -> Option<Option<ShareKind>> {
    c.voice_in(lounge)
        .into_iter()
        .find(|s| s.user_id == user)?
        .sharing
        .map(|s| s.kind)
}

async fn shows(c: &ClientHandle, lounge: ChannelId, user: UserId, want: Option<ShareKind>) -> bool {
    let want = want.map(Some);
    eventually(T, || async { shown(c, lounge, user) == want }).await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_goes_into_your_call_and_others_see_it_until_you_stop(pool: PgPool) {
    let env = env(pool).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let lounge = voice_channel(&env, &alice).await;
    assert_eq!(
        alice.share_screen(WINDOW).await,
        Err(ShareError::NotInCall),
        "no call to share into"
    );
    join(&alice, lounge).await;
    join(&bob, lounge).await;

    let mut events = alice.events();
    alice.share_screen(WINDOW).await.unwrap();
    assert_eq!(alice.screen_share(), ScreenShare::On(WINDOW));
    on_alice.with(0, |c| assert_eq!(c.shared, [WINDOW], "captured once"));
    let told = async { while events.recv().await.unwrap() != ClientEvent::ShareChanged {} };
    tokio::time::timeout(T, told).await.expect("announced");
    assert!(
        shows(&bob, lounge, env.s.alice, Some(ShareKind::Window)).await,
        "bob sees alice share a window"
    );

    alice.stop_screen_share().await;
    assert_eq!(alice.screen_share(), ScreenShare::Stopped(ShareStop::You));
    on_alice.with(0, |c| assert_eq!(c.stops, 1, "capture stopped"));
    assert!(
        shows(&bob, lounge, env.s.alice, None).await,
        "and bob sees it end"
    );
    assert_eq!(alice.call_state(), CallState::Connected, "the call goes on");
}

/// The announcement alone being refused would leave the window captured and sent, and seen
/// by everyone once the role isn't tried out any more.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_trying_out_a_role_nothing_is_captured_and_no_room_joined(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let (ws, public) = (env.s.ws_a, ChannelKind::Public);
    let other = alice.create_channel(ws, "balcony", public, ChannelMedium::Voice);
    let other = other.await.unwrap();
    join(&alice, lounge).await;

    alice.try_out(ws, Standing::built_in(Role::Member), Vec::new());
    let refused = alice.share_screen(WINDOW).await;
    let why = refused.expect_err("refused").to_string();
    assert!(why.contains("trying out"), "{why}");
    let refused = alice.start_camera().await;
    let why = refused.expect_err("refused").to_string();
    assert!(why.contains("trying out"), "{why}");
    let mut events = alice.events();
    let refused = alice.join_voice(other).await;
    assert!(
        matches!(&refused, Err(ClientError::Refused(why)) if why.contains("trying out")),
        "{refused:?}"
    );
    assert!(events.try_recv().is_err(), "not even for a moment");
    engine.with(0, |c| assert!(c.shared.is_empty(), "never captured"));
    assert_eq!(alice.screen_share(), ScreenShare::Off);
    assert_eq!(alice.my_voice_channel(), Some(lounge));

    alice.stop_trying_out();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(shown(&alice, lounge, env.s.alice), None, "nor later");
    alice.share_screen(WINDOW).await.unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_that_cant_start_says_why_and_shows_nothing(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    engine.refuse_shares.store(true, Ordering::SeqCst);

    let refused = alice.share_screen(WINDOW).await;
    assert!(
        matches!(&refused, Err(ShareError::Failed(why)) if why.contains("gone")),
        "{refused:?}"
    );
    assert!(matches!(
        alice.screen_share(),
        ScreenShare::Stopped(ShareStop::Failed(_))
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(shown(&alice, lounge, env.s.alice), None, "never shown");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_picker_closed_without_a_choice_is_called_off_not_failed(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    engine.cancel_shares.store(true, Ordering::SeqCst);

    assert_eq!(
        alice.share_screen(ShareTarget::SystemPicker).await,
        Err(ShareError::Cancelled)
    );
    assert_eq!(
        alice.screen_share(),
        ScreenShare::Stopped(ShareStop::You),
        "you called it off: nothing went wrong"
    );
    assert_eq!(shown(&alice, lounge, env.s.alice), None, "never shown");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_app_learns_what_this_device_can_share_from_its_engine(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    assert_eq!(alice.share_support().picking, SharePicking::List);
    assert!(!alice.share_support().system_audio, "as its engine says");
    assert_eq!(
        alice.share_sources().await,
        Ok(fake_sources()),
        "listed outside a call too, for the picker"
    );

    let config = env.config(env.origin(), "bob");
    let bob = ClientHandle::login(config, "bob", support::PW, None)
        .await
        .unwrap();
    assert!(
        matches!(bob.share_support().picking, SharePicking::Unavailable(_)),
        "an app without a call engine can't share"
    );
    assert_eq!(bob.share_sources().await, Ok(Vec::new()));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_stops_when_the_window_closes(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&alice, lounge, env.s.alice, Some(ShareKind::Window)).await);

    engine.report(
        0,
        CallEvent::ShareEnded(ShareSlot::First, CaptureEnd::SourceClosed),
    );
    let closed = || async { alice.screen_share() == ScreenShare::Stopped(ShareStop::SourceClosed) };
    assert!(eventually(T, closed).await);
    engine.with(0, |c| assert_eq!(c.stops, 1, "the share is taken out"));
    assert!(
        shows(&alice, lounge, env.s.alice, None).await,
        "and the server told"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_stops_when_you_leave(pool: PgPool) {
    let env = env(pool).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, env.s.alice, Some(ShareKind::Window)).await);

    alice.leave_voice().await.unwrap();
    let left = || async { alice.screen_share() == ScreenShare::Stopped(ShareStop::Left) };
    assert!(eventually(T, left).await);
    on_alice.with(0, |c| assert!(c.hung_up, "with the call"));

    // Back in the same channel: a new call, and nothing shared until you share again.
    join(&alice, lounge).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(on_alice.placed(), 2);
    on_alice.with(1, |c| assert!(c.shared.is_empty(), "not started again"));
    assert_eq!(shown(&bob, lounge, env.s.alice), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_stops_when_the_seat_moves_to_another_device(pool: PgPool) {
    let env = env(pool).await;
    let (on_laptop, on_desktop) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let laptop = device(&env, env.origin(), "alice", "laptop", &on_laptop).await;
    let desktop = device(&env, env.origin(), "alice", "desktop", &on_desktop).await;
    let lounge = voice_channel(&env, &laptop).await;
    join(&laptop, lounge).await;
    laptop.share_screen(WINDOW).await.unwrap();
    assert!(shows(&desktop, lounge, env.s.alice, Some(ShareKind::Window)).await);

    join(&desktop, lounge).await;
    let moved = || async { laptop.screen_share() == ScreenShare::Stopped(ShareStop::Left) };
    assert!(eventually(T, moved).await, "the laptop's share stops");
    on_laptop.with(0, |c| assert!(c.hung_up));
    assert!(shows(&desktop, lounge, env.s.alice, None).await);

    // The desktop shares now; the laptop's late word on its own share doesn't end it.
    desktop.share_screen(ShareTarget::Screen(1)).await.unwrap();
    assert!(shows(&laptop, lounge, env.s.alice, Some(ShareKind::Screen)).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        shown(&laptop, lounge, env.s.alice),
        Some(Some(ShareKind::Screen))
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_dropped_call_ends_the_share_and_it_isnt_started_again(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&alice, lounge, env.s.alice, Some(ShareKind::Window)).await);

    // The engine's own reconnect keeps it.
    engine.report(0, CallEvent::Reconnecting);
    engine.report(0, CallEvent::Reconnected);
    let up = || async { alice.call_state() == CallState::Connected };
    assert!(eventually(T, up).await);
    assert_eq!(alice.screen_share(), ScreenShare::On(WINDOW));

    engine.report(0, CallEvent::Ended(CallEnd::Lost));
    let again = || async { engine.placed() == 2 && alice.call_state() == CallState::Connected };
    assert!(eventually(T, again).await, "the call is back");
    assert_eq!(
        alice.screen_share(),
        ScreenShare::Stopped(ShareStop::CallLost)
    );
    engine.with(1, |c| assert!(c.shared.is_empty(), "not resumed by itself"));
    assert!(
        shows(&alice, lounge, env.s.alice, None).await,
        "and not shown"
    );
}

/// The sound of a share doesn't come back either, on whatever pass the new call has.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_dropped_call_doesnt_bring_the_sound_of_your_share_back(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.sound_of.lock().unwrap() = Some(SoundOf::Computer);
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    alice.send_share_sound(true, 0);
    let asked = || async { engine.sounds() == [true] };
    assert!(eventually(T, asked).await);
    engine.report(0, CallEvent::ShareSound(ShareSoundState::On));

    engine.report(0, CallEvent::Ended(CallEnd::Lost));
    let again = || async { engine.placed() == 2 && alice.call_state() == CallState::Connected };
    assert!(eventually(T, again).await, "the call is back");
    assert_eq!(alice.your_share_sound(), None);
    alice.share_screen(WINDOW).await.unwrap();
    let state = alice.your_share_sound().map(|sound| sound.state);
    assert_eq!(state, Some(ShareSoundState::Off), "nor with the next share");
    engine.with(1, |c| assert!(c.sounds.is_empty()));
}

/// Muted for everyone, the call is told, for the sound of your share; also while the app's
/// own connection is away.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_for_everyone_holds_the_sound_of_your_share_back(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = env.client("alice").await;
    let bob = device(&env, via_proxy, "bob", "bob", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&bob, lounge).await;
    let told = async |all: &[bool]| {
        let same = || async { engine.with(0, |c| c.held_back == all) };
        assert!(
            eventually(T, same).await,
            "{:?}",
            engine.with(0, |c| c.held_back.clone())
        );
    };
    told(&[]).await;
    // Your own mute is your microphone's.
    bob.set_self_mute(true).await.unwrap();
    let ws = env.s.ws_a;
    alice.mute_in_voice(ws, env.s.bob, 15).await.unwrap();
    told(&[true]).await;
    cut_off(&proxy, &bob).await;
    proxy.set_accepting(true);
    let back = || async {
        bob.connection() == ConnectionState::Online && bob.microphone_held_back().is_some()
    };
    assert!(eventually(T, back).await);
    // More than once: what's let in only for a moment is easily missed.
    for _ in 0..5 {
        cut_off(&proxy, &bob).await;
        proxy.set_accepting(true);
        assert!(eventually(T, back).await);
        told(&[true]).await;
    }
    alice.unmute_in_voice(ws, env.s.bob).await.unwrap();
    let free = || async { bob.microphone_held_back().is_none() };
    assert!(eventually(T, free).await);
    let over = || async { engine.with(0, |c| c.held_back.last() == Some(&false)) };
    assert!(eventually(T, over).await, "until it's over");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_the_server_forgot_on_reconnecting_is_told_again(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, via_proxy, "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, env.s.alice, Some(ShareKind::Window)).await);

    // Alice's connection to our server drops and comes back; the media call doesn't.
    // The server starts her not sharing, and her app, still sharing, says so again.
    let forgot = Arc::new(AtomicU32::new(0));
    let watcher = {
        let (bob, forgot) = (bob.clone(), forgot.clone());
        let alice_id = env.s.alice;
        tokio::spawn(async move {
            let mut events = bob.events();
            while events.recv().await.is_ok() {
                if shown(&bob, lounge, alice_id).is_none() {
                    forgot.fetch_add(1, Ordering::SeqCst);
                }
            }
        })
    };
    proxy.cut_all().await;
    let back = || async {
        alice.connection() == ConnectionState::Online
            && shown(&bob, lounge, env.s.alice) == Some(Some(ShareKind::Window))
            && forgot.load(Ordering::SeqCst) > 0
    };
    assert!(
        eventually(T, back).await,
        "forgotten, then shown again (forgotten {} times)",
        forgot.load(Ordering::SeqCst)
    );
    watcher.abort();
    assert_eq!(alice.screen_share(), ScreenShare::On(WINDOW));
    on_alice.with(0, |c| {
        assert_eq!(c.shared.len(), 1, "capture never restarted")
    });
}

/// The same while trying out a role: the window is still captured and sent, so others have
/// to see that it is.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_that_goes_on_is_told_again_while_trying_out_a_role(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let on_alice = Arc::new(FakeEngine::default());
    let alice = device(&env, via_proxy, "alice", "alice", &on_alice).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    let told = || async {
        let seats = env.hub.voice_states(&[lounge]);
        seats.iter().any(|s| s.sharing.is_some())
    };
    assert!(eventually(T, told).await);

    alice.try_out(env.s.ws_a, Standing::built_in(Role::Member), Vec::new());
    support::cut_off(&proxy, &alice).await;
    proxy.set_accepting(true);
    support::back_online(&[&alice]).await;
    assert!(eventually(T, told).await, "told again");
    assert_eq!(alice.screen_share(), ScreenShare::On(WINDOW));
    on_alice.with(0, |c| assert_eq!(c.shared.len(), 1));
}

/// Since when `c` shows `user` sharing in `lounge`.
fn since(c: &ClientHandle, lounge: ChannelId, user: UserId) -> Option<time::OffsetDateTime> {
    let seats = c.voice_in(lounge);
    let seat = seats.into_iter().find(|s| s.user_id == user)?;
    Some(seat.sharing?.since)
}

/// The server restarts under a share (`voice.reclaim.v1`): the call and the share go on,
/// so whoever watches it still does, and it's the same share, by the time it began.
/// Stopped and started again while the server was away, it's another one. Only stopped (a lock
/// of the computer does that too), nobody is shown one afterwards.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_goes_on_through_a_restart_of_the_server(pool: PgPool) {
    let media = Arc::default();
    let mut env = Env::with_config(pool, config(&media)).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    let began = since(&bob, lounge, a);
    bob.watch_share(a);
    assert!(eventually(T, || async { on_bob.watches(0, a) }).await);

    let away = || async { alice.connection() != ConnectionState::Online && !bob.voice_known() };
    let as_seen = || {
        let (known, seats) = (bob.voice_known(), bob.voice_in(lounge));
        let alice = alice.voice_debug();
        format!(
            "bob is {:?}, knows the seats: {known}, {seats:?}; alice: {alice}",
            bob.connection()
        )
    };
    // Bob's app shows the old seats until it's told the new ones.
    let back =
        || async { alice.voice_known() && bob.voice_known() && since(&bob, lounge, a).is_some() };
    env.stop_server().await;
    assert!(eventually(T, away).await);
    env.start_server_with(config(&media)).await;
    assert!(eventually(BACK, back).await, "{}", as_seen());
    assert_eq!(since(&bob, lounge, a), began, "the same share");
    assert!(on_bob.watches(0, a));
    assert!(on_bob.comes_to_play(a, 70).await, "heard again");

    env.stop_server().await;
    assert!(eventually(T, away).await);
    assert!(on_bob.comes_to_play(a, 0).await, "no share on screen");
    alice.stop_screen_share().await;
    alice.share_screen(WINDOW).await.unwrap();
    env.start_server_with(config(&media)).await;
    assert!(eventually(BACK, back).await, "{}", as_seen());
    assert!(since(&bob, lounge, a) > began, "another one");
    let closed = || async { !on_bob.watches(0, a) && bob.watched_shares().is_empty() };
    assert!(eventually(T, closed).await, "it waits to be opened");

    env.stop_server().await;
    assert!(eventually(T, away).await);
    alice.stop_screen_share().await;
    env.start_server_with(config(&media)).await;
    let seated =
        || async { bob.voice_known() && bob.voice_in(lounge).iter().any(|seat| seat.user_id == a) };
    assert!(eventually(BACK, seated).await, "{}", as_seen());
    assert!(since(&bob, lounge, a).is_none(), "back without a share");
    env.stop_server().await;
}

/// The same, with Bob back a moment before Alice, and the answer that gives him his seat only
/// after the gateway told him of hers: she's in the call, and so is her share.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_comes_back_while_you_are_answered_isnt_missing(pool: PgPool) {
    let media = Arc::default();
    let mut env = Env::with_config(pool, config(&media)).await;
    let (hers, his) = (
        FaultProxy::start(env.addr).await,
        FaultProxy::start(env.addr).await,
    );
    let through = |proxy: &FaultProxy| Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = || Arc::new(FakeEngine::default());
    let alice = device(&env, through(&hers), "alice", "alice", &engine()).await;
    let bob = device(&env, through(&his), "bob", "bob", &engine()).await;
    let (a, b) = (env.s.alice, env.s.bob);
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);

    env.stop_server().await;
    support::gone_offline(&[&alice, &bob]).await;
    hers.set_accepting(false);
    his.hold_answers(Some(&format!("PUT /v1/channels/{lounge}/voice/reclaim")));
    env.start_server_with(config(&media)).await;
    let seated = || async {
        let seats = env.hub.voice_states(&[lounge]);
        seats.iter().any(|seat| seat.user_id == b)
    };
    assert!(eventually(BACK, seated).await, "{}", bob.voice_debug());
    hers.set_accepting(true);
    let told = || async { since(&bob, lounge, a).is_some() };
    assert!(eventually(BACK, told).await, "{}", alice.voice_debug());
    // Told to the server only once the answer was taken in.
    bob.set_self_mute(true).await.unwrap();
    let muted = || async {
        let seats = env.hub.voice_states(&[lounge]);
        seats.iter().any(|seat| seat.user_id == b && seat.self_mute)
    };
    assert!(!muted().await, "his answer is still on its way");

    his.hold_answers(None);
    assert!(eventually(T, muted).await, "{}", bob.voice_debug());
    assert!(told().await, "{:?}", bob.voice_in(lounge));
    env.stop_server().await;
}

/// Muted for everyone, the call is held back all through a restart of the server, and let go
/// once that says the mute is over.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_for_everyone_holds_through_a_restart(pool: PgPool) {
    let media = Arc::default();
    let mut env = Env::with_config(pool, config(&media)).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = env.client("alice").await;
    let bob = device(&env, env.origin(), "bob", "bob", &engine).await;
    let (ws, b) = (env.s.ws_a, env.s.bob);
    let lounge = voice_channel(&env, &alice).await;
    join(&bob, lounge).await;
    alice.mute_in_voice(ws, b, 15).await.unwrap();
    let held = || engine.with(0, |c| c.held_back.clone());
    assert!(eventually(T, || async { held() == [true] }).await);

    env.stop_server().await;
    let away = || async { bob.connection() != ConnectionState::Online };
    assert!(eventually(T, away).await);
    env.start_server_with(config(&media)).await;
    let back = || async { bob.voice_known() && alice.connection() == ConnectionState::Online };
    assert!(eventually(BACK, back).await, "{}", bob.voice_debug());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(held(), [true], "all along");
    let why = bob.microphone_held_back();
    assert!(why.is_some(), "{}", bob.voice_debug());
    assert_eq!(engine.placed(), 1, "in the same call");
    alice.unmute_in_voice(ws, b).await.unwrap();
    assert!(eventually(T, || async { held() == [true, false] }).await);
    env.stop_server().await;
}

/// The same while his seat is long in coming: the media server has just started too, and his
/// connection drops as he asks. The server says of everything he may send only once he's back,
/// and until then nothing is let in: not the microphone, nor the sound of a share.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_for_everyone_holds_while_the_seat_is_long_in_coming(pool: PgPool) {
    let media: Arc<FakeMediaServer> = Arc::default();
    let mut env = Env::with_config(pool, config(&media)).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = env.client("alice").await;
    let his = FaultProxy::start(env.addr).await;
    let through = Url::parse(&format!("http://{}", his.addr())).unwrap();
    let bob = device(&env, through, "bob", "bob", &engine).await;
    let (ws, b) = (env.s.ws_a, env.s.bob);
    let lounge = voice_channel(&env, &alice).await;
    join(&bob, lounge).await;
    alice.mute_in_voice(ws, b, 15).await.unwrap();
    // Every time either was let in or not, so a moment counts too.
    let held = || engine.with(0, |c| (c.held_back.clone(), c.muted, c.opened));
    let shut = || (vec![true], true, 0);
    let closed = || async { held() == shut() };
    assert!(eventually(T, closed).await, "{:?}", held());

    env.stop_server().await;
    media.empty.store(true, Ordering::SeqCst);
    env.start_server_with(config(&media)).await;
    let asks = format!("PUT /v1/channels/{lounge}/voice/reclaim");
    let asked = async |more: usize| {
        let so_far = his.asked_for(&asks);
        let again = || async { his.asked_for(&asks) >= so_far + more };
        assert!(eventually(BACK, again).await, "{}", bob.voice_debug());
    };
    asked(3).await;
    assert_eq!(held(), shut(), "asking");
    for _ in 0..3 {
        cut_off(&his, &bob).await;
        his.set_accepting(true);
        asked(2).await;
        assert_eq!(held(), shut(), "asking on another connection");
    }
    assert!(!bob.voice_known() && bob.voice_here() == Some(lounge));

    media.empty.store(false, Ordering::SeqCst);
    assert!(eventually(BACK, || async { bob.voice_known() }).await);
    let told = || async { bob.microphone_held_back().is_some() };
    assert!(eventually(T, told).await, "{}", bob.voice_debug());
    assert_eq!(held(), shut(), "back in his seat");
    assert_eq!(engine.placed(), 1, "in the same call");
    alice.unmute_in_voice(ws, b).await.unwrap();
    let over = || async { held() == (vec![true, false], true, 0) };
    assert!(eventually(T, over).await, "it takes a press: {:?}", held());
    env.stop_server().await;
}

/// The mute ends while the server is down. His seat is given back, but the connection drops
/// before he hears of it, and the next one has his seat and nothing that holds him back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_that_ended_in_a_restart_is_over_though_the_answer_was_lost(pool: PgPool) {
    let media: Arc<FakeMediaServer> = Arc::default();
    let mut env = Env::with_config(pool, config(&media)).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = env.client("alice").await;
    let his = FaultProxy::start(env.addr).await;
    let through = Url::parse(&format!("http://{}", his.addr())).unwrap();
    let bob = device(&env, through, "bob", "bob", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&bob, lounge).await;
    (alice.mute_in_voice(env.s.ws_a, env.s.bob, 15))
        .await
        .unwrap();
    let held = || engine.with(0, |c| c.held_back.clone());
    assert!(eventually(T, || async { held() == [true] }).await);

    env.stop_server().await;
    (sqlx::query("UPDATE voice_mutes SET until = now()").execute(&env.pool))
        .await
        .unwrap();
    // It gives no seat back yet, so that he's sure to have heard who sits where before.
    media.empty.store(true, Ordering::SeqCst);
    let asks = format!("PUT /v1/channels/{lounge}/voice/reclaim");
    his.hold_answers(Some(&asks));
    env.start_server_with(config(&media)).await;
    let answered = || his.holds_answer(&asks);
    assert!(eventually(BACK, answered).await, "{}", bob.voice_debug());
    his.hold_gateway(true);
    media.empty.store(false, Ordering::SeqCst);
    assert!(his.cut_unanswered(&asks).await);
    let given = || async { answered().await && alice.voice_in(lounge).len() == 1 };
    assert!(eventually(BACK, given).await, "{}", bob.voice_debug());
    assert!(bob.microphone_held_back().is_some(), "he hasn't heard");

    cut_off(&his, &bob).await;
    his.hold_gateway(false);
    his.hold_answers(None);
    let asked = his.asked_for(&asks);
    his.set_accepting(true);
    assert!(eventually(BACK, || async { bob.voice_known() }).await);
    assert_eq!(his.asked_for(&asks), asked, "his seat was there");
    let free = || async { bob.microphone_held_back().is_none() && held() == [true, false] };
    assert!(eventually(T, free).await, "{}", bob.voice_debug());
    assert_eq!(engine.placed(), 1, "in the same call");
    assert!(engine.with(0, |c| c.muted), "it takes a press");
    bob.set_self_mute(false).await.unwrap();
    assert!(eventually(T, || async { !engine.with(0, |c| c.muted) }).await);
    env.stop_server().await;
}

/// The sharer isn't back after a restart: their share may go on, so it stays open, but
/// it isn't on screen, and unheard until it's known to be the one you opened.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_whose_sharer_isnt_back_yet_is_open_and_silent(pool: PgPool) {
    let media = Arc::default();
    let mut env = Env::with_config(pool, config(&media)).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    bob.watch_share(a);
    assert!(on_bob.comes_to_play(a, 70).await);

    env.stop_server().await;
    assert!(on_bob.comes_to_play(a, 0).await);
    let said = on_bob.with(0, |c| c.volumes.len());
    alice.shutdown().await;
    env.start_server_with(config(&media)).await;
    assert!(eventually(BACK, || async { bob.voice_known() }).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(bob.others_coming_back() && since(&bob, lounge, a).is_none());
    assert!(on_bob.watches(0, a), "she may be on her way back");
    let heard = on_bob.with(0, |c| c.volumes[said..].to_vec());
    assert!(heard.iter().all(|(_, volume, _)| *volume == 0), "{heard:?}");
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_is_received_only_once_watched_and_frames_wait_to_be_taken(pool: PgPool) {
    let env = env(pool).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!on_bob.watches(0, a), "not received until bob opens it");

    let mut events = bob.events();
    bob.watch_share(a);
    assert!(
        eventually(T, || async { on_bob.watches(0, a) }).await,
        "now it is"
    );
    on_bob.send_frame(0, a, 4);
    on_bob.send_frame(0, a, 6);
    let waiting = async {
        loop {
            if let ClientEvent::ShareFrame { share } = events.recv().await.unwrap() {
                return share;
            }
        }
    };
    assert_eq!(tokio::time::timeout(T, waiting).await.unwrap(), a.into());
    let frame = bob.share_frame(a).expect("a frame waits");
    assert_eq!(frame.width, 6, "the newest");
    assert!(bob.share_frame(a).is_none(), "taken");

    bob.unwatch_share(a);
    assert!(eventually(T, || async { !on_bob.watches(0, a) }).await);

    // Watching again, then the share ends: the watch is forgotten with it.
    bob.watch_share(a);
    assert!(eventually(T, || async { on_bob.watches(0, a) }).await);
    alice.stop_screen_share().await;
    let forgotten = || async { !on_bob.watches(0, a) && bob.watched_shares().is_empty() };
    assert!(eventually(T, forgotten).await, "the share ended");
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!on_bob.watches(0, a), "a new share waits to be opened");
}

/// Bob was away while alice stopped, and shares something else by the time he's back: he
/// opened the first share, not this one. One that went on meanwhile stays open.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_begun_while_you_were_offline_isnt_the_one_you_opened(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, via_proxy, "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    bob.watch_share(a);
    assert!(eventually(T, || async { on_bob.watches(0, a) }).await);

    assert!(on_bob.comes_to_play(a, 70).await, "as loud as at first");

    cut_off(&proxy, &bob).await;
    assert!(on_bob.comes_to_play(a, 0).await, "no share on screen");
    bob.set_share_volume(a, ShareVolume::new(30));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(on_bob.plays(a), Some(0), "turned down, but still unseen");
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    assert!(on_bob.comes_to_play(a, 30).await, "the same share: heard");
    assert!(on_bob.watches(0, a), "and still open");

    cut_off(&proxy, &bob).await;
    assert!(on_bob.comes_to_play(a, 0).await, "no share on screen");
    alice.stop_screen_share().await;
    alice.share_screen(WINDOW).await.unwrap();
    let said = on_bob.with(0, |c| c.volumes.len());
    assert!(on_bob.watches(0, a), "he can't know yet");
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    let closed = || async { !on_bob.watches(0, a) && bob.watched_shares().is_empty() };
    assert!(
        eventually(T, closed).await,
        "another share waits to be opened"
    );
    assert_eq!(
        on_bob.with(0, |c| c.volumes.len()),
        said,
        "and was never heard"
    );
}

/// Alice stops, and shares something else at once, while the server hears late that she
/// stopped. Until it does, Bob's app takes whatever she shares for what he opened: so the new
/// one waits, and he neither sees nor hears it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_next_share_waits_until_the_last_is_over_for_everybody(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, via_proxy, "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    bob.watch_share(a);
    assert!(on_bob.comes_to_play(a, 70).await);

    let stop = "DELETE /v1/voice/share";
    proxy.hold_requests(Some(stop));
    let again = async {
        alice.stop_screen_share().await;
        alice.share_screen(WINDOW).await.unwrap();
    };
    let meanwhile = async {
        assert!(eventually(T, || async { proxy.asked_for(stop) == 1 }).await);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(on_bob.watches(0, a), "he can't know yet");
        let (stops, shares) = on_alice.with(0, |c| (c.stops, c.shared.len()));
        assert_eq!((stops, shares), (1, 1), "stopped, and nothing new so far");
        proxy.hold_requests(None);
    };
    tokio::join!(again, meanwhile);
    let closed = || async { !on_bob.watches(0, a) && bob.watched_shares().is_empty() };
    assert!(
        eventually(T, closed).await,
        "the new one waits to be opened"
    );
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    assert!(!on_bob.watches(0, a));
    let heard = on_bob.with(0, |c| c.volumes.len());
    assert_eq!(heard, 1, "only the one he opened");
}

const STOP: &str = "DELETE /v1/voice/share";
const START: &str = "PUT /v1/voice/share";

/// `c` stops its share, which the server doesn't hear of, and shares a window once it has
/// waited long enough for that. Nobody waits for the seconds: the clock moves only when told.
async fn shares_next_with_a_stop_owed(c: &ClientHandle, proxy: &FaultProxy) {
    let asked = proxy.asked_for(STOP);
    proxy.hold_requests(Some(STOP));
    let _stopping = c.stop_screen_share();
    assert!(eventually(T, || async { proxy.asked_for(STOP) > asked }).await);
    tokio::time::pause();
    let over = || c.screen_share() == ScreenShare::Stopped(ShareStop::You);
    tokio::time::advance(TAKE_BACK - Duration::from_secs(1)).await;
    assert!(!settles(over).await, "it waits for the server");
    assert_eq!(c.screen_share(), ScreenShare::Stopping);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(settles(over).await, "but not for ever");
    tokio::time::resume();
    c.share_screen(WINDOW).await.unwrap();
}

/// The same, but the server isn't reached in time, and the next one starts: it's told of that
/// one only once it took the last back. Until then Bob can't tell the two apart.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_that_takes_too_long_is_told_before_the_next_share(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, via_proxy, "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    let first = since(&bob, lounge, a);
    bob.watch_share(a);
    assert!(on_bob.comes_to_play(a, 70).await);

    shares_next_with_a_stop_owed(&alice, &proxy).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(since(&bob, lounge, a), first, "the server can't know yet");
    assert_eq!(proxy.asked_for(START), 1, "nor is it told of the next");
    // That stop never arrives.
    assert!(proxy.cut_unanswered(STOP).await);
    proxy.hold_requests(None);
    let closed = || async { !on_bob.watches(0, a) && bob.watched_shares().is_empty() };
    assert!(eventually(T, closed).await, "the one he opened is over");
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    assert!(since(&bob, lounge, a) > first, "another one");
    assert!(!on_bob.watches(0, a), "which waits to be opened");
    assert_eq!((proxy.asked_for(STOP), proxy.asked_for(START)), (2, 2));
}

/// The server restarts meanwhile. What went on through that comes back as the same share, and
/// the next one isn't what it last showed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_begun_with_a_stop_owed_doesnt_come_back_as_the_last_one(pool: PgPool) {
    let media = Arc::default();
    let mut env = Env::with_config(pool, config(&media)).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, via_proxy, "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    let first = since(&bob, lounge, a);
    bob.watch_share(a);
    assert!(on_bob.comes_to_play(a, 70).await);

    shares_next_with_a_stop_owed(&alice, &proxy).await;
    env.stop_server().await;
    let away = || async { alice.connection() != ConnectionState::Online && !bob.voice_known() };
    assert!(eventually(T, away).await);
    assert!(on_bob.comes_to_play(a, 0).await, "no share on screen");
    let heard = on_bob.with(0, |c| c.volumes.len());
    proxy.cut_all().await;
    proxy.hold_requests(None);
    env.start_server_with(config(&media)).await;
    let another = || async { bob.voice_known() && since(&bob, lounge, a) > first };
    assert!(eventually(BACK, another).await, "another one");
    let closed = || async { !on_bob.watches(0, a) && bob.watched_shares().is_empty() };
    assert!(eventually(T, closed).await, "it waits to be opened");
    let heard_since = on_bob.with(0, |c| c.volumes[heard..].to_vec());
    assert_eq!(heard_since, [], "and was never heard");
    env.stop_server().await;
}

/// The call can go on while YAPP's server is out of reach: what you close then closes then.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_you_close_while_offline_closes_at_once(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, via_proxy, "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    bob.watch_share(a);
    assert!(eventually(T, || async { on_bob.watches(0, a) }).await);

    cut_off(&proxy, &bob).await;
    bob.unwatch_share(a);
    assert!(
        eventually(T, || async { !on_bob.watches(0, a) }).await,
        "closed while offline"
    );
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!on_bob.watches(0, a), "and stays closed");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn blocking_someone_closes_their_share_and_unblocking_leaves_it_to_you(pool: PgPool) {
    let env = env(pool).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    bob.watch_share(a);
    assert!(eventually(T, || async { on_bob.watches(0, a) }).await);

    bob.block(a).await.unwrap();
    assert!(bob.watched_shares().is_empty(), "as the app hears of it");
    assert!(eventually(T, || async { !on_bob.watches(0, a) }).await);
    bob.watch_share(a);
    assert!(bob.watched_shares().is_empty(), "not while they're blocked");

    bob.unblock(a).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!on_bob.watches(0, a), "it waits for you to open it");
    bob.watch_share(a);
    assert!(eventually(T, || async { on_bob.watches(0, a) }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn how_loud_someones_shares_play_is_yours_to_say_and_kept_on_this_device(pool: PgPool) {
    let env = env(pool).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let a = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, a, Some(ShareKind::Window)).await);
    let said = || on_bob.with(0, |c| c.volumes.clone());
    let to = |percent, before| (a.to_string(), percent, before);

    assert_eq!(bob.share_volume(a), ShareVolume::default());
    bob.watch_share(a);
    assert!(eventually(T, || async { on_bob.watches(0, a) }).await);
    assert_eq!(said(), [to(70, true)], "said before it's received");
    bob.set_share_volume(a, ShareVolume::new(25));
    assert!(eventually(T, || async { said().len() == 2 }).await);
    assert_eq!(said()[1], to(25, false), "at once");
    assert_eq!(bob.share_volume(env.s.bob), ShareVolume::default());

    let config = ClientConfig {
        call_engine: Some(on_bob.clone()),
        ..env.config(env.origin(), "bob")
    };
    bob.shutdown().await;
    let bob = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(bob.share_volume(a), ShareVolume::new(25), "remembered");
}

const TILE: PreviewSize = PreviewSize {
    width: 512,
    height: 288,
    fps: 15,
};

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_own_share_is_drawn_from_what_is_captured_only_while_the_app_shows_it(pool: PgPool) {
    let env = env(pool).await;
    let on_alice = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let me = env.s.alice;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(
        !alice.your_share_shows_this_app(ShareSlot::First),
        "a window of another app"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        on_alice.previews(0),
        None,
        "not drawn until the app shows it"
    );

    let mut events = alice.events();
    alice.show_your_share(Some(TILE));
    assert!(eventually(T, || async { on_alice.previews(0) == Some(TILE) }).await);
    on_alice.send_own_frame(0, 4);
    on_alice.send_own_frame(0, 6);
    let waiting = async {
        loop {
            if let ClientEvent::ShareFrame { share } = events.recv().await.unwrap() {
                return share;
            }
        }
    };
    assert_eq!(tokio::time::timeout(T, waiting).await.unwrap(), me.into());
    assert_eq!(
        alice.share_frame(me).expect("waiting").width,
        6,
        "the newest"
    );

    let enlarged = PreviewSize {
        width: 1600,
        height: 900,
        fps: 30,
    };
    alice.show_your_share(Some(enlarged));
    assert!(eventually(T, || async { on_alice.previews(0) == Some(enlarged) }).await);

    alice.show_your_share(None);
    assert!(
        eventually(T, || async { on_alice.previews(0).is_none() }).await,
        "out of view: nothing is drawn"
    );
    assert!(alice.share_frame(me).is_none());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_that_comes_back_draws_your_share_again_as_the_app_still_shows_it(pool: PgPool) {
    let env = env(pool).await;
    let on_alice = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.show_your_share(Some(TILE));
    assert!(eventually(T, || async { on_alice.previews(0) == Some(TILE) }).await);

    on_alice.report(0, CallEvent::Ended(CallEnd::Lost));
    assert!(eventually(T, || async { on_alice.placed() == 2 }).await);
    assert!(
        eventually(T, || async { on_alice.previews(1) == Some(TILE) }).await,
        "the new call is told too"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_that_captures_this_app_says_so(pool: PgPool) {
    let env = env(pool).await;
    let on_alice = Arc::new(FakeEngine::default());
    on_alice.shares_show_us.store(true, Ordering::SeqCst);
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(ShareTarget::Screen(1)).await.unwrap();
    assert!(
        alice.your_share_shows_this_app(ShareSlot::First),
        "drawn here it would show itself"
    );

    // The capture finds one of its windows out of it, or in it again, as it goes on.
    for shows in [false, true] {
        on_alice.report(0, CallEvent::ShareShowsThisApp(ShareSlot::First, shows));
        let heard = || async { alice.your_share_shows_this_app(ShareSlot::First) == shows };
        assert!(eventually(T, heard).await, "{shows}");
    }

    alice.stop_screen_share().await;
    assert!(
        !alice.your_share_shows_this_app(ShareSlot::First),
        "no share, nothing to show"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_app_is_left_out_of_your_shares_until_you_say_otherwise(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    let screen = ShareTarget::Screen(1);
    assert!(alice.hides_app_in_shares(), "until you change it");
    assert_eq!(alice.app_in_your_shares(), None, "nothing is shared");
    alice.share_screen(screen).await.unwrap();
    assert_eq!(alice.app_in_your_shares(), Some(AppInShare::LeftOut));

    // Whatever is chosen meanwhile, what's said is of the share that is on.
    alice.set_hides_app_in_shares(false);
    assert!(!alice.hides_app_in_shares(), "at once");
    assert_eq!(alice.app_in_your_shares(), Some(AppInShare::LeftOut));
    engine.shares_show_us.store(true, Ordering::SeqCst);
    alice.share_screen(screen).await.unwrap();
    assert_eq!(alice.app_in_your_shares(), Some(AppInShare::Seen));
    alice.set_hides_app_in_shares(true);
    assert_eq!(
        alice.app_in_your_shares(),
        Some(AppInShare::Seen),
        "it's hidden once a share is without it, not before"
    );

    // It's to be left out, and the system doesn't do it.
    alice.share_screen(screen).await.unwrap();
    assert_eq!(alice.app_in_your_shares(), Some(AppInShare::Seen));
    assert_eq!(
        engine.with(0, |c| c.hidden_from.clone()),
        [true, false, true]
    );
    engine.report(0, CallEvent::ShareShowsThisApp(ShareSlot::First, false));
    let left_out = || async { alice.app_in_your_shares() == Some(AppInShare::LeftOut) };
    assert!(eventually(T, left_out).await, "a later look did");
    alice.stop_screen_share().await;
    assert_eq!(alice.app_in_your_shares(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whether_the_app_is_in_your_shares_is_remembered_on_this_device(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let mut alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    for hides in [false, true] {
        alice.set_hides_app_in_shares(hides);
        alice.shutdown().await;
        alice = ClientHandle::restore(config.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(alice.hides_app_in_shares(), hides, "another run");
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whether_the_graphics_chip_may_is_remembered_and_said_before_each_share(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let said = || std::mem::take(&mut *engine.on_chip.lock().unwrap());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    assert!(alice.can_share_on_chip() && alice.shares_on_chip());
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(ShareTarget::Screen(1)).await.unwrap();
    assert_eq!(said(), [true]);
    alice.set_shares_on_chip(false);
    assert_eq!(said(), [false], "at once");
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert!(!alice.shares_on_chip());
    join(&alice, lounge).await;
    alice.share_screen(ShareTarget::Screen(1)).await.unwrap();
    assert_eq!(said(), [false]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn hiding_your_own_share_is_remembered_on_this_device(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    assert!(!alice.your_share_hidden(), "shown until you hide it");
    alice.hide_your_share(true);
    assert!(alice.your_share_hidden(), "at once");
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert!(alice.your_share_hidden(), "remembered");
    assert!(
        !alice.your_terminal_hidden(),
        "a terminal is hidden by itself"
    );
    alice.hide_your_terminal(true);
    alice.hide_your_share(false);
    assert!(!alice.your_share_hidden() && alice.your_terminal_hidden());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn where_the_chat_of_your_call_goes_is_remembered_on_this_device(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    assert_eq!(alice.chat_place(), None, "until you choose");
    alice.shutdown().await;
    for place in ChatPlace::ALL {
        let alice = ClientHandle::restore(config.clone())
            .await
            .unwrap()
            .unwrap();
        alice.keep_chat_place(place);
        alice.shutdown().await;

        let alice = ClientHandle::restore(config.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(alice.chat_place(), Some(place), "another run");
        alice.shutdown().await;
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn how_you_arranged_a_room_s_tiles_is_remembered_on_this_device(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let mut rooms = alice.arranged_rooms();
    assert_eq!(rooms, ArrangedRooms::default());
    let (lounge, user) = (ChannelId::new(), UserId::new());
    let tile = |kind, bigger| ArrangedTile {
        kind,
        user,
        bigger,
        away: 0,
    };
    let tiles = vec![tile(TileKind::Share, true), tile(TileKind::Person, false)];
    rooms.keep(lounge, Some(tiles.clone()));
    alice.keep_arranged_rooms(&rooms);
    alice.shutdown().await;

    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(alice.arranged_rooms().of(lounge), Some(&tiles[..]));
    alice.shutdown().await;
}

/// As when the screen locks just after the press: neither is awaited before the other.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_taken_back_at_once_is_never_captured(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;

    let share = alice.share_screen(WINDOW);
    let stop = alice.stop_screen_share();
    stop.await;
    assert_eq!(share.await, Err(ShareError::Stopped));
    assert_eq!(alice.screen_share().target(), None);
    engine.with(0, |c| assert!(c.shared.is_empty(), "not for a moment"));

    alice.share_screen(WINDOW).await.unwrap();
    assert_eq!(alice.screen_share(), ScreenShare::On(WINDOW));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_stopped_while_the_call_reconnects_stays_so(pool: PgPool) {
    let env = env(pool).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, env.s.alice, Some(ShareKind::Window)).await);

    on_alice.report(0, CallEvent::Reconnecting);
    let away = || async { alice.call_state() == CallState::Reconnecting };
    assert!(eventually(T, away).await);
    alice.stop_screen_share().await;
    on_alice.with(0, |c| assert_eq!(c.stops, 1, "without waiting"));
    on_alice.report(0, CallEvent::Reconnected);
    let up = || async { alice.call_state() == CallState::Connected };
    assert!(eventually(T, up).await);
    assert_eq!(alice.screen_share(), ScreenShare::Stopped(ShareStop::You));
    on_alice.with(0, |c| assert_eq!(c.shared, [WINDOW], "not again"));
    assert!(shows(&bob, lounge, env.s.alice, None).await);
}

/// Your camera, mute and the rest of the call don't wait for a share that takes its time
/// to stop.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_that_stops_slowly_holds_nothing_up(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();

    let (stopped, stopping) = oneshot::channel();
    *engine.stopping.lock().unwrap() = Some(stopping);
    let stop = tokio::spawn({
        let alice = alice.clone();
        async move { alice.stop_screen_share().await }
    });
    let is_stopping = || async { alice.screen_share() == ScreenShare::Stopping };
    assert!(eventually(T, is_stopping).await);
    alice.set_self_mute(true).await.unwrap();
    // Well within the time a share is given to stop.
    let muted = || async { engine.with(0, |c| c.muted) };
    assert!(eventually(Duration::from_secs(1), muted).await);
    assert_eq!(alice.screen_share(), ScreenShare::Stopping, "still at it");
    assert_eq!(alice.share_screen(WINDOW).await, Err(ShareError::Busy));

    stopped.send(()).unwrap();
    tokio::time::timeout(T, stop).await.unwrap().unwrap();
    assert_eq!(alice.screen_share(), ScreenShare::Stopped(ShareStop::You));
    alice.share_screen(WINDOW).await.unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_sound_of_your_share_goes_along_only_once_you_turn_it_on_for_that_share(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let of = SoundOf::App(Some("Films".into()));
    *engine.sound_of.lock().unwrap() = Some(of.clone());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let is = |state: ShareSoundState| {
        let sound = Some(OwnShareSound {
            of: of.clone(),
            state,
        });
        eventually(T, {
            let alice = &alice;
            move || {
                let sound = sound.clone();
                async move { alice.your_share_sound() == sound }
            }
        })
    };
    join(&alice, lounge).await;
    alice.send_share_sound(true, 0);
    alice.share_screen(WINDOW).await.unwrap();
    assert!(is(ShareSoundState::Off).await, "asked for before the share");
    assert!(engine.sounds().is_empty());

    alice.send_share_sound(true, 0);
    assert!(is(ShareSoundState::Starting).await, "not said to be on yet");
    assert_eq!(engine.sounds(), [true]);
    engine.report(0, CallEvent::ShareSound(ShareSoundState::On));
    assert!(is(ShareSoundState::On).await);
    engine.report(0, CallEvent::ShareSound(ShareSoundState::NotAllowed));
    assert!(is(ShareSoundState::NotAllowed).await);
    alice.send_share_sound(false, 0);
    assert!(is(ShareSoundState::Off).await);
    assert_eq!(engine.sounds(), [true, false]);
    assert_eq!(alice.screen_share(), ScreenShare::On(WINDOW), "only that");

    alice.send_share_sound(true, 0);
    assert!(is(ShareSoundState::Starting).await);
    engine.report(0, CallEvent::ShareSound(ShareSoundState::On));
    assert!(is(ShareSoundState::On).await);
    engine.report(0, CallEvent::ShareShowsThisApp(ShareSlot::First, true));
    let shows_us = || async { alice.your_share_shows_this_app(ShareSlot::First) };
    assert!(eventually(T, shows_us).await);
    assert!(is(ShareSoundState::On).await, "as it was");
    alice.share_screen(ShareTarget::Screen(1)).await.unwrap();
    assert!(
        is(ShareSoundState::Off).await,
        "another share starts without"
    );
    alice.stop_screen_share().await;
    assert_eq!(alice.your_share_sound(), None);
    engine.report(0, CallEvent::ShareSound(ShareSoundState::On));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(alice.your_share_sound(), None, "a late word");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_that_can_have_no_sound_is_never_asked_for_any(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert_eq!(alice.your_share_sound(), None);
    alice.send_share_sound(true, 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(alice.your_share_sound(), None);
    assert!(engine.sounds().is_empty());
}
