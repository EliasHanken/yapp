//! Camera rides on the call (camera plan slice 3): you turn it on in the call this device
//! holds, the server is told before anything is sent (and may refuse: the room's cap),
//! others see it on until you turn it off, leave or lose the call, and it never comes
//! back by itself. Others' cameras are received without a click, but only while the app
//! draws them and at the size it draws them.
//!
//! Before that, the preview shows you your own camera, in a call or not, and lets go of it
//! as soon as you're done with it (slice 7).
//!
//! Both ends of the media server are fakes, as in tests/sharing.rs. crates/media-livekit's
//! tests/camera.rs carries a generated camera through a real LiveKit.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, eventually};
use tokio::sync::oneshot;
use url::Url;
use yapp_client_core::call::{
    AudioDeviceLists, BackgroundError, BlurStrength, BoxFuture, BuiltinBackground, Call,
    CallControls, CallEnd, CallEngine, CallError, CallEvent, CallEvents, CallState, CameraEffect,
    CameraEffectFallback, CameraError, CameraFinder, CameraFinding, CameraHold, CameraLook,
    CameraPreview, CameraQuality, CameraSetup, CameraStop, CameraView, CaptureEnd, ChosenCamera,
    Connected, DeviceKind, DeviceSelection, MOST_PICTURES, MeasuredStats, MediaPass, OpenCamera,
    PersonVolumes, Picture, PictureId, PreviewEnd, PreviewNews, PreviewOf, PreviewRequest,
    PreviewSize, SelfView, ShareFrame, ShareFrames, TileSize, TileSizes, YourCamera,
};
use yapp_client_core::{ClientConfig, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, UserId};
use yapp_protocol::http::MediaEngine;
use yapp_server::media::{Credential, MediaBackend, Occupant, Pass, Present};

const T: Duration = support::PATIENCE;
/// The server forgets a camera when the app's connection to it drops, and takes out whoever
/// goes on sending one it doesn't know of. So the app says that it's on while trying out a
/// role, too.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_camera_that_is_on_is_told_again_while_trying_out_a_role(pool: PgPool) {
    let env = env(pool, 12).await;
    let proxy = support::proxy::FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = device_via(&env, via_proxy, "alice", &engine).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    alice.start_camera().await.unwrap();
    assert!(env.hub.camera_on(env.s.alice, room));

    let member = yapp_domain::Standing::built_in(yapp_domain::Role::Member);
    alice.try_out(env.s.ws_a, member, Vec::new());
    support::cut_off(&proxy, &alice).await;
    proxy.set_accepting(true);
    support::back_online(&[&alice]).await;
    let told = || async { env.hub.camera_on(env.s.alice, room) };
    assert!(eventually(T, told).await, "told again");
    assert_eq!(alice.camera(), YourCamera::On);
    engine.with(0, |c| assert_eq!((c.starts, c.stops), (1, 0)));
}

const TILE: TileSize = TileSize {
    width: 320,
    height: 180,
};
const BIG: TileSize = TileSize {
    width: 1280,
    height: 720,
};

#[derive(Debug, Default)]
struct FakeMediaServer;

impl MediaBackend for FakeMediaServer {
    fn engine(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn admit(&self, pass: &Pass) -> Credential {
        Credential {
            url: "wss://media.example.test".into(),
            token: format!("pass-for-{}", pass.user),
        }
    }

    fn admit_speaker(&self, _: &yapp_server::media::SpeakerPass) -> Credential {
        unreachable!("no bot plays here")
    }

    fn occupants(&self) -> yapp_server::media::BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn restrict<'a>(
        &'a self,
        _: &'a Occupant,
        _: &'a yapp_server::media::MaySend,
    ) -> yapp_server::media::BoxFuture<'a, anyhow::Result<Option<yapp_server::media::Connection>>>
    {
        Box::pin(async { Ok(None) })
    }

    fn evict<'a>(
        &'a self,
        _: &'a Occupant,
    ) -> yapp_server::media::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// What client-core asked of one call.
#[derive(Debug, Default)]
struct Placed {
    /// How the camera was to be opened each time it was started.
    setups: Vec<CameraSetup>,
    /// Times the camera was started, and stopped.
    starts: u32,
    stops: u32,
    /// The cameras it receives now, by identity, at what size.
    watching: HashMap<String, (TileSize, ShareFrames)>,
    events: Option<CallEvents>,
    /// What the call was told to do to the camera's frames, in order.
    looks: Vec<CameraLook>,
    /// How the call was last told to treat the microphone.
    controls: Option<CallControls>,
    /// Your camera is open in it.
    open: bool,
    hung_up: bool,
}

/// Connects every call at once, has a camera, and records what each call is asked.
#[derive(Debug, Default)]
struct FakeEngine {
    calls: Arc<Mutex<Vec<Placed>>>,
    /// The person's answer to the system's question about the camera, still to come;
    /// `None`: allowed already.
    asking: Mutex<Option<oneshot::Receiver<bool>>>,
    /// The cameras opened for a preview.
    previews: Arc<Mutex<Vec<Previewed>>>,
    /// The next camera to be turned off in a call closes once this says so.
    closing: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    /// The next camera to be opened, in a call or for a preview, opens once this says so.
    opening: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
}

/// What client-core asked of one camera opened for a preview.
#[derive(Debug)]
struct Previewed {
    setup: CameraSetup,
    /// What was to be done to its frames, and how it was to be shown, in order.
    looks: Vec<CameraLook>,
    views: Vec<SelfView>,
    frames: ShareFrames,
    events: CallEvents,
    open: bool,
}

struct FakeCamera {
    camera: ChosenCamera,
    previews: Arc<Mutex<Vec<Previewed>>>,
    index: usize,
    hold: Option<CameraHold>,
}

/// How long a preview's camera takes to close once it's let go of.
const CLOSING: Duration = Duration::from_millis(100);

impl OpenCamera for FakeCamera {
    fn set_look(&self, look: CameraLook, frames: ShareFrames) {
        let mut previews = self.previews.lock().unwrap();
        previews[self.index].looks.push(look);
        previews[self.index].frames = frames;
    }

    fn show(&self, view: SelfView) {
        self.previews.lock().unwrap()[self.index].views.push(view);
    }

    fn camera(&self) -> ChosenCamera {
        self.camera.clone()
    }
}

/// The system's default camera, as long as a preview is opening.
fn lid() -> ChosenCamera {
    ChosenCamera {
        id: "lid".into(),
        name: "Lid".into(),
    }
}

impl Drop for FakeCamera {
    fn drop(&mut self) {
        let (previews, index) = (self.previews.clone(), self.index);
        let hold = self.hold.take();
        std::thread::spawn(move || {
            std::thread::sleep(CLOSING);
            previews.lock().unwrap()[index].open = false;
            drop(hold);
        });
    }
}

impl CallEngine for FakeEngine {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        Box::pin(async { Ok(AudioDeviceLists::default()) })
    }

    fn has_camera(&self) -> bool {
        true
    }

    fn allow_camera(&self) -> BoxFuture<'static, Result<(), CallError>> {
        let asking = self.asking.lock().unwrap().take();
        Box::pin(async move {
            let yes = match asking {
                Some(answer) => answer.await == Ok(true),
                None => true,
            };
            yes.then_some(()).ok_or(CallError::CameraDenied)
        })
    }

    fn preview_camera(
        &self,
        request: PreviewRequest,
    ) -> BoxFuture<'static, Result<Box<dyn OpenCamera>, CallError>> {
        let previews = self.previews.clone();
        let opening = self.opening.lock().unwrap().take();
        Box::pin(async move {
            if let Some(opens) = opening {
                let _ = opens.await;
            }
            let camera = request.setup.camera.clone().unwrap_or_else(lid);
            let index = {
                let mut all = previews.lock().unwrap();
                assert!(all.iter().all(|p| !p.open), "one camera at a time");
                all.push(Previewed {
                    setup: request.setup,
                    looks: vec![request.look],
                    views: vec![request.view],
                    frames: request.frames,
                    events: request.events,
                    open: true,
                });
                all.len() - 1
            };
            Ok(Box::new(FakeCamera {
                camera,
                previews,
                index,
                hold: Some(request.hold),
            }) as Box<dyn OpenCamera>)
        })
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
            let mut calls = self.calls.lock().unwrap();
            calls.push(Placed {
                events: Some(events),
                ..Placed::default()
            });
            Ok(Connected {
                call: Box::new(FakeCall {
                    calls: self.calls.clone(),
                    index: calls.len() - 1,
                    closing: self.closing.clone(),
                    opening: self.opening.clone(),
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
    closing: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    opening: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
}

impl FakeCall {
    fn with<R>(&self, f: impl FnOnce(&mut Placed) -> R) -> R {
        f(&mut self.calls.lock().unwrap()[self.index])
    }
}

impl Call for FakeCall {
    fn apply(&self, controls: CallControls) {
        self.with(|c| c.controls = Some(controls));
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
        self.with(|c| (c.open, c.hung_up) = (false, true));
        Box::pin(async {})
    }

    fn start_camera(&self, setup: CameraSetup) -> BoxFuture<'static, Result<(), CallError>> {
        let stops = self.with(|c| {
            c.starts += 1;
            c.setups.push(setup);
            c.stops
        });
        let opening = self.opening.lock().unwrap().take();
        let (calls, index) = (self.calls.clone(), self.index);
        Box::pin(async move {
            if let Some(opens) = opening {
                let _ = opens.await;
            }
            let call = &mut calls.lock().unwrap()[index];
            // As an engine must: called off meanwhile, it doesn't open.
            call.open = call.stops == stops && !call.hung_up;
            (call.open)
                .then_some(())
                .ok_or(CallError::Camera("called off".into()))
        })
    }

    fn stop_camera(&self) -> BoxFuture<'static, ()> {
        self.with(|c| (c.open, c.stops) = (false, c.stops + 1));
        let closing = self.closing.lock().unwrap().take();
        Box::pin(async move {
            if let Some(closed) = closing {
                let _ = closed.await;
            }
        })
    }

    fn watch_camera(&self, identity: &str, size: TileSize, frames: ShareFrames) {
        self.with(|c| c.watching.insert(identity.to_owned(), (size, frames)));
    }

    fn resize_camera(&self, identity: &str, size: TileSize) {
        self.with(|c| {
            if let Some(watch) = c.watching.get_mut(identity) {
                watch.0 = size;
            }
        });
    }

    fn unwatch_camera(&self, identity: &str) {
        self.with(|c| c.watching.remove(identity));
    }

    fn set_camera_look(&self, look: CameraLook) {
        self.with(|c| c.looks.push(look));
    }
}

impl FakeEngine {
    /// The system asks the person the next time the camera is turned on; the sender is
    /// their answer.
    fn asks(&self) -> oneshot::Sender<bool> {
        let (answer, asking) = oneshot::channel();
        *self.asking.lock().unwrap() = Some(asking);
        answer
    }

    /// The next camera turned off in a call stays open until the sender says so.
    fn closes_slowly(&self) -> oneshot::Sender<()> {
        let (closed, closing) = oneshot::channel();
        *self.closing.lock().unwrap() = Some(closing);
        closed
    }

    /// The next camera to be opened isn't open until the sender says so.
    fn opens_slowly(&self) -> oneshot::Sender<()> {
        let (opened, opening) = oneshot::channel();
        *self.opening.lock().unwrap() = Some(opening);
        opened
    }

    /// Whether a camera is open, in any call or preview.
    fn camera_open(&self) -> bool {
        self.previews().1 || self.calls.lock().unwrap().iter().any(|c| c.open)
    }

    /// Cameras asked of any call or preview so far.
    fn cameras_started(&self) -> usize {
        let in_calls: u32 = self.calls.lock().unwrap().iter().map(|c| c.starts).sum();
        self.previews().0 + in_calls as usize
    }

    /// The cameras opened for a preview so far, and whether one is open now.
    fn previews(&self) -> (usize, bool) {
        let all = self.previews.lock().unwrap();
        (all.len(), all.iter().any(|p| p.open))
    }

    fn preview<R>(&self, i: usize, f: impl FnOnce(&Previewed) -> R) -> R {
        f(&self.previews.lock().unwrap()[i])
    }

    fn placed(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn with<R>(&self, i: usize, f: impl FnOnce(&Placed) -> R) -> R {
        f(&self.calls.lock().unwrap()[i])
    }

    fn report(&self, i: usize, event: CallEvent) {
        self.with(i, |c| c.events.as_ref().unwrap().send(event));
    }

    /// At what size call `i` receives `user`'s camera now, if at all.
    fn receives(&self, i: usize, user: UserId) -> Option<TileSize> {
        self.with(i, |c| {
            c.watching.get(&user.to_string()).map(|(size, _)| *size)
        })
    }

    /// Send a frame `width` wide of `user`'s camera, as the engine would on receiving it.
    fn send_frame(&self, i: usize, user: UserId, width: u32) {
        let frames = self.with(i, |c| {
            c.watching.get(&user.to_string()).map(|w| w.1.clone())
        });
        frames.expect("received").send(ShareFrame {
            width,
            height: 2,
            picture: Picture::Bgra(Arc::from(vec![0u8; width as usize * 8])),
        });
    }
}

async fn env(pool: PgPool, max_cameras: usize) -> Env {
    let config = yapp_server::app::Config {
        media: Some(Arc::new(FakeMediaServer)),
        voice_max_cameras: max_cameras,
        // One test signs in over and over.
        login_attempts: (1_000, Duration::from_secs(1)),
        login_attempts_per_ip: (1_000, Duration::from_secs(1)),
        // And turns the camera on and off faster than anyone does.
        voice_changes_per_user: (1_000, Duration::from_secs(1)),
        ..support::server_config()
    };
    Env::with_config(pool, config).await
}

/// `user` signed in on their own device, whose calls go to `engine`.
async fn device(env: &Env, user: &str, engine: &Arc<FakeEngine>) -> ClientHandle {
    device_via(env, env.origin(), user, engine).await
}

/// The same, with the server at `origin`.
async fn device_via(env: &Env, origin: Url, user: &str, engine: &Arc<FakeEngine>) -> ClientHandle {
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(origin, user)
    };
    let c = ClientHandle::login(config, user, support::PW, None)
        .await
        .unwrap();
    let up = || async { c.connection() == ConnectionState::Online };
    assert!(eventually(T, up).await);
    c
}

async fn lounge(env: &Env, c: &ClientHandle) -> ChannelId {
    c.create_channel(
        env.s.ws_a,
        "lounge",
        ChannelKind::Public,
        ChannelMedium::Voice,
    )
    .await
    .unwrap()
}

/// Join `lounge` once `c` can see it, and wait for the call.
async fn join(c: &ClientHandle, lounge: ChannelId) {
    let joined = || async { c.join_voice(lounge).await.is_ok() };
    assert!(eventually(T, joined).await, "joined");
    let up = || async { c.call_state() == CallState::Connected };
    assert!(eventually(T, up).await, "the call is up");
}

/// Whether `c` comes to show `user`'s camera in `lounge` as `on`.
async fn shows_camera(c: &ClientHandle, lounge: ChannelId, user: UserId, on: bool) -> bool {
    let shown = || async {
        c.voice_in(lounge)
            .iter()
            .any(|s| s.user_id == user && s.camera == on)
    };
    eventually(T, shown).await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_camera_goes_into_your_call_and_others_see_it_until_you_turn_it_off(pool: PgPool) {
    let env = env(pool, 12).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    assert!(
        alice.camera_available(),
        "this server and this engine carry cameras"
    );
    let room = lounge(&env, &alice).await;
    assert_eq!(alice.start_camera().await, Err(CameraError::NotInCall));
    join(&alice, room).await;
    join(&bob, room).await;

    let mut events = alice.events();
    alice.start_camera().await.unwrap();
    assert_eq!(alice.camera(), YourCamera::On);
    on_alice.with(0, |c| assert_eq!(c.starts, 1, "opened once"));
    let told = async { while events.recv().await.unwrap() != ClientEvent::CameraChanged {} };
    tokio::time::timeout(T, told).await.expect("said");
    assert!(
        shows_camera(&bob, room, env.s.alice, true).await,
        "bob sees it on"
    );

    alice.stop_camera().await;
    assert_eq!(alice.camera(), YourCamera::Stopped(CameraStop::You));
    on_alice.with(0, |c| assert_eq!(c.stops, 1, "closed"));
    assert!(
        shows_camera(&bob, room, env.s.alice, false).await,
        "and off"
    );
    assert_eq!(alice.call_state(), CallState::Connected, "the call goes on");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_full_room_refuses_one_more_camera_before_anything_is_sent(pool: PgPool) {
    let env = env(pool, 1).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    join(&bob, room).await;
    alice.start_camera().await.unwrap();
    assert!(shows_camera(&bob, room, env.s.alice, true).await);

    let refused = bob.start_camera().await;
    assert_eq!(refused, Err(CameraError::Full));
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("someone has to turn theirs off"),
        "said plainly"
    );
    assert_eq!(bob.camera(), YourCamera::Stopped(CameraStop::Full));
    on_bob.with(0, |c| assert_eq!(c.starts, 0, "the camera never opened"));

    alice.stop_camera().await;
    assert!(shows_camera(&bob, room, env.s.alice, false).await);
    bob.start_camera().await.unwrap();
    assert!(
        shows_camera(&alice, room, env.s.bob, true).await,
        "room for one now"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nothing_is_said_or_opened_until_the_person_allows_the_camera(pool: PgPool) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", &engine).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    let start = || {
        let alice = alice.clone();
        tokio::spawn(async move { alice.start_camera().await })
    };
    let starting = || async { alice.camera() == YourCamera::Starting };
    let mine = || alice.voice_in(room).iter().any(|s| s.camera);

    // While the system's question is up: nobody is told, nothing opens.
    let answer = engine.asks();
    let turning_on = start();
    assert!(eventually(T, starting).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!mine(), "the server isn't told yet");
    engine.with(0, |c| assert_eq!(c.starts, 0, "nothing opens yet"));
    // Turned off again before they answer: a late yes opens nothing.
    alice.stop_camera().await;
    assert_eq!(turning_on.await.unwrap(), Err(CameraError::Stopped));
    let _ = answer.send(true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(alice.camera(), YourCamera::Stopped(CameraStop::You));
    assert!(!mine());
    engine.with(0, |c| assert_eq!(c.starts, 0, "not wanted any more"));

    // No: said as that, and still nobody was told.
    let answer = engine.asks();
    let turning_on = start();
    assert!(eventually(T, starting).await);
    answer.send(false).unwrap();
    assert_eq!(turning_on.await.unwrap(), Err(CameraError::Denied));
    assert_eq!(alice.camera(), YourCamera::Stopped(CameraStop::Denied));
    engine.with(0, |c| assert_eq!(c.starts, 0));

    // Yes: on.
    let answer = engine.asks();
    let turning_on = start();
    assert!(eventually(T, starting).await);
    answer.send(true).unwrap();
    assert_eq!(turning_on.await.unwrap(), Ok(()));
    engine.with(0, |c| assert_eq!(c.starts, 1));
    assert!(shows_camera(&alice, room, env.s.alice, true).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_camera_does_not_come_back_after_a_reconnect(pool: PgPool) {
    let env = env(pool, 12).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    join(&bob, room).await;
    alice.start_camera().await.unwrap();
    assert!(shows_camera(&bob, room, env.s.alice, true).await);

    on_alice.report(0, CallEvent::Ended(CallEnd::Lost));
    let again = || async { on_alice.placed() == 2 && alice.call_state() == CallState::Connected };
    assert!(eventually(T, again).await, "the call is back");
    assert_eq!(alice.camera(), YourCamera::Stopped(CameraStop::CallLost));
    on_alice.with(1, |c| assert_eq!(c.starts, 0, "not opened again by itself"));
    assert!(
        shows_camera(&bob, room, env.s.alice, false).await,
        "and withdrawn from the server"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_camera_that_goes_away_is_turned_off_and_withdrawn(pool: PgPool) {
    let env = env(pool, 12).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    join(&bob, room).await;
    alice.start_camera().await.unwrap();
    assert!(shows_camera(&bob, room, env.s.alice, true).await);

    on_alice.report(0, CallEvent::CameraEnded(CaptureEnd::SourceClosed));
    let off = || async { alice.camera() == YourCamera::Stopped(CameraStop::SourceClosed) };
    assert!(eventually(T, off).await);
    on_alice.with(0, |c| assert_eq!(c.stops, 1, "closed"));
    assert!(shows_camera(&bob, room, env.s.alice, false).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn others_cameras_come_without_a_click_but_only_while_drawn(pool: PgPool) {
    let env = env(pool, 12).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    join(&bob, room).await;
    let tiles = CameraView::Tiles(TileSizes::all(TILE));
    bob.show_cameras(tiles.clone());
    alice.start_camera().await.unwrap();

    let received = || async { on_bob.receives(0, env.s.alice) == Some(TILE) };
    assert!(
        eventually(T, received).await,
        "received at tile size, no click"
    );
    assert!(bob.received_cameras().contains(&env.s.alice));
    assert_eq!(on_alice.receives(0, env.s.alice), None, "never your own");

    let mut events = bob.events();
    on_bob.send_frame(0, env.s.alice, 320);
    let waiting = async {
        loop {
            if let ClientEvent::CameraFrame { user_id } = events.recv().await.unwrap() {
                break user_id;
            }
        }
    };
    assert_eq!(tokio::time::timeout(T, waiting).await.unwrap(), env.s.alice);
    assert_eq!(bob.camera_frame(env.s.alice).map(|f| f.width), Some(320));

    bob.show_cameras(CameraView::Enlarged(env.s.alice, BIG));
    let enlarged = || async { on_bob.receives(0, env.s.alice) == Some(BIG) };
    assert!(eventually(T, enlarged).await, "enlarged: the full size");

    bob.show_cameras(CameraView::Hidden);
    let paused = || async { on_bob.receives(0, env.s.alice).is_none() };
    assert!(eventually(T, paused).await, "not drawn: paused");
    assert!(bob.received_cameras().is_empty());

    bob.show_cameras(tiles);
    assert!(eventually(T, received).await, "drawn again");
    alice.stop_camera().await;
    let gone = || async { on_bob.receives(0, env.s.alice).is_none() };
    assert!(eventually(T, gone).await, "turned off: no longer received");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_camera_effect_is_strong_blur_until_changed_applied_during_a_call_and_kept(
    pool: PgPool,
) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, "alice", &engine).await;
    assert_eq!(
        alice.camera_effect(),
        CameraEffect::Blur(BlurStrength::STRONG)
    );
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    let last_look = |want: fn(&CameraLook) -> bool| {
        let engine = engine.clone();
        async move {
            let told = || async { engine.with(0, |c| c.looks.last().is_some_and(want)) };
            eventually(T, told).await
        }
    };
    assert!(
        last_look(|l| *l == CameraLook::Blur(BlurStrength::STRONG)).await,
        "the call hears the effect before any camera"
    );

    // Changed while the camera is on: it stays on.
    alice.start_camera().await.unwrap();
    let mut events = alice.events();
    alice.set_camera_effect(CameraEffect::Background(BuiltinBackground::Dusk));
    assert_eq!(
        alice.camera_effect(),
        CameraEffect::Background(BuiltinBackground::Dusk)
    );
    let told = async { while events.recv().await.unwrap() != ClientEvent::CameraEffectChanged {} };
    tokio::time::timeout(T, told).await.expect("said");
    assert!(
        last_look(|l| matches!(l, CameraLook::Image(p) if (p.width(), p.height()) == (1280, 720)))
            .await
    );
    assert_eq!(alice.camera(), YourCamera::On);

    // The engine's word on why it isn't running as chosen, until the camera is off.
    engine.report(
        0,
        CallEvent::CameraEffect(Some(CameraEffectFallback::TooSlow)),
    );
    let slow = || async { alice.camera_effect_fallback() == Some(CameraEffectFallback::TooSlow) };
    assert!(eventually(T, slow).await);
    engine.report(0, CallEvent::CameraEffect(None));
    assert!(eventually(T, || async { alice.camera_effect_fallback().is_none() }).await);
    engine.report(
        0,
        CallEvent::CameraEffect(Some(CameraEffectFallback::Reduced)),
    );
    let reduced = || async { alice.camera_effect_fallback().is_some() };
    assert!(eventually(T, reduced).await);
    let went = CameraFinding {
        finder: CameraFinder::Yapp,
        pictures: 90,
        in_time: 0,
        to_beside: 1,
        to_yapp: 1,
        median_wait: Duration::ZERO,
        most_wait: Duration::from_millis(20),
        strength: None,
        size: (1280, 720),
        rate: 30,
    };
    assert_eq!(alice.camera_finding(), None);
    engine.report(0, CallEvent::CameraFinding(went));
    assert!(eventually(T, || async { alice.camera_finding() == Some(went) }).await);
    alice.stop_camera().await;
    assert_eq!(alice.camera_finding(), Some(went), "to be read afterwards");
    assert_eq!(
        alice.camera_effect_fallback(),
        None,
        "no camera, nothing to say"
    );

    // Your own picture: prepared, chosen, sent to the call as 1280×720.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("holiday.png");
    image::RgbImage::from_pixel(300, 400, image::Rgb([10, 200, 30]))
        .save(&file)
        .unwrap();
    alice.import_camera_background(&file).await.unwrap();
    assert_eq!(
        alice.camera_effect(),
        CameraEffect::YourPicture(PictureId::FIRST)
    );
    assert!(
        last_look(|l| matches!(l, CameraLook::Image(p) if p.rgb()[..3] == [10, 200, 30])).await,
        "the picture, cropped to fill"
    );
    alice.set_camera_effect(CameraEffect::Blur(BlurStrength::LIGHT));
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(
        alice.camera_effect(),
        CameraEffect::Blur(BlurStrength::LIGHT),
        "remembered"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_own_pictures_are_kept_up_to_six_and_the_one_removed_gives_way_to_blur(pool: PgPool) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = device(&env, "alice", &engine).await;
    let dir = tempfile::tempdir().unwrap();
    let picture = |red: u8| {
        let file = dir.path().join(format!("{red}.png"));
        let picture = image::RgbImage::from_pixel(32, 18, image::Rgb([red, 200, 30]));
        picture.save(&file).unwrap();
        file
    };
    assert_eq!(alice.camera_pictures().await, []);
    alice.import_camera_background(&picture(1)).await.unwrap();
    let mut all = vec![PictureId::FIRST];
    for red in 2..=MOST_PICTURES as u8 {
        all.push(alice.add_camera_picture(&picture(red)).await.unwrap());
    }
    // Refused before it's even looked at.
    let nothing = dir.path().join("nothing.png");
    let one_more = alice.add_camera_picture(&nothing).await;
    assert_eq!(one_more, Err(BackgroundError::TooMany));
    let ids = |client: ClientHandle| async move {
        let pictures = client.camera_pictures().await;
        pictures.iter().map(|p| p.id).collect::<Vec<_>>()
    };
    assert_eq!(ids(alice.clone()).await, all);
    let small = alice.camera_picture_thumbnail(all[3], 16, 9).await.unwrap();
    assert_eq!(small.rgb()[..3], [4, 200, 30], "each its own");
    let first = CameraEffect::YourPicture(PictureId::FIRST);
    assert_eq!(alice.camera_effect(), first, "adding one chooses none");

    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    let sent = |want: fn(&CameraLook) -> bool| {
        let engine = engine.clone();
        async move {
            let told = || async { engine.with(0, |c| c.looks.last().is_some_and(want)) };
            eventually(T, told).await
        }
    };
    alice.set_camera_effect(CameraEffect::Blur(BlurStrength::new(30)));
    assert!(sent(|l| *l == CameraLook::Blur(BlurStrength::new(30))).await);
    alice.set_camera_effect(CameraEffect::YourPicture(all[3]));
    assert!(sent(|l| matches!(l, CameraLook::Image(p) if p.rgb()[..3] == [4, 200, 30])).await);

    // Another's removal changes nothing for the one behind you.
    alice.remove_camera_picture(all[1]).await.unwrap();
    assert_eq!(alice.camera_effect(), CameraEffect::YourPicture(all[3]));
    let mut events = alice.events();
    alice.change_effect_settings(|s| s.keep_in_middle = true);
    let told = async { while events.recv().await.unwrap() != ClientEvent::CameraEffectChanged {} };
    tokio::time::timeout(T, told).await.expect("said");
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(alice.camera_effect(), CameraEffect::YourPicture(all[3]));
    let settings = alice.effect_settings();
    assert_eq!(
        settings.blur.get(),
        30,
        "the last blur, for going back to it"
    );
    assert!(settings.keep_in_middle && !settings.better_light);
    alice.remove_camera_picture(all[3]).await.unwrap();
    let strong = CameraEffect::Blur(BlurStrength::STRONG);
    assert_eq!(alice.camera_effect(), strong, "never no effect");
    alice.remove_camera_picture(all[3]).await.unwrap();
    assert_eq!(ids(alice.clone()).await, [all[0], all[2], all[4], all[5]]);
}

const PANE: PreviewSize = PreviewSize {
    width: 640,
    height: 360,
    fps: 30,
};

/// The next news of `preview` that isn't about the effect.
async fn news(preview: &CameraPreview) -> Option<PreviewNews> {
    let next = async {
        loop {
            match preview.next().await {
                Some(PreviewNews::Effect(_)) => {}
                news => return news,
            }
        }
    };
    tokio::time::timeout(T, next).await.expect("news")
}

/// One row of `width` pixels.
fn picture(width: u32) -> ShareFrame {
    ShareFrame {
        width,
        height: 1,
        picture: Picture::Bgra(Arc::from(vec![0u8; width as usize * 4])),
    }
}

/// What the picture `width` wide that `news` is shows.
fn shown(news: Option<PreviewNews>, width: u32) -> PreviewOf {
    match news {
        Some(PreviewNews::Picture(frame, of)) if frame.width == width => of,
        other => panic!("a picture {width} wide, not {other:?}"),
    }
}

fn ended(news: Option<PreviewNews>) -> PreviewEnd {
    match news {
        Some(PreviewNews::Ended(why)) => why,
        other => panic!("over, not {other:?}"),
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_preview_shows_you_to_yourself_and_follows_your_choices(pool: PgPool) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", &engine).await;
    assert!(alice.has_camera());

    // In no call at all; strong blur from its first picture; mirrored.
    let preview = alice.preview_camera(PANE);
    assert!(eventually(T, || async { engine.previews() == (1, true) }).await);
    engine.preview(0, |p| {
        assert_eq!(p.looks, [CameraLook::Blur(BlurStrength::STRONG)]);
        assert_eq!(p.setup, CameraSetup::default());
        let mirrored = SelfView {
            size: PANE,
            mirrored: true,
        };
        assert_eq!(p.views, [mirrored]);
        p.frames.send(picture(7));
    });
    let of = shown(news(&preview).await, 7);
    assert!(alice.shows_your_camera(&of), "as you'd be seen");
    let with_the_last_effect = engine.preview(0, |p| p.frames.clone());

    // Another effect, and how you see yourself: the same camera goes on.
    alice.set_camera_effect(CameraEffect::Blur(BlurStrength::LIGHT));
    alice.change_camera_settings(|s| s.mirror = false);
    let followed = || async {
        engine.preview(0, |p| {
            p.looks.last() == Some(&CameraLook::Blur(BlurStrength::LIGHT))
                && p.views.last().is_some_and(|v| !v.mirrored)
        })
    };
    assert!(eventually(T, followed).await);
    engine.preview(0, |p| {
        assert!(!p.looks.contains(&CameraLook::None), "{:?}", p.looks);
    });
    assert_eq!(engine.previews(), (1, true));
    // What was shown isn't what others would get any more, nor is a picture still on its
    // way with the last effect; the next one is.
    assert!(!alice.shows_your_camera(&of));
    with_the_last_effect.send(picture(8));
    assert!(!alice.shows_your_camera(&shown(news(&preview).await, 8)));
    engine.preview(0, |p| p.frames.send(picture(9)));
    let of = shown(news(&preview).await, 9);
    assert!(alice.shows_your_camera(&of));

    // Another camera: this one closes before that one opens (the fake insists).
    let desk = ChosenCamera {
        id: "2".into(),
        name: "Desk".into(),
    };
    alice.change_camera_settings(|s| s.camera = Some(desk.clone()));
    assert!(eventually(T, || async { engine.previews() == (2, true) }).await);
    engine.preview(1, |p| assert_eq!(p.setup.camera, Some(desk)));
    assert!(
        !alice.shows_your_camera(&of),
        "another room, for all you know"
    );

    // Done with it: closed, and a late frame shows nothing.
    preview.close().await;
    assert_eq!(engine.previews(), (2, false));
    engine.preview(1, |p| {
        p.frames.send(picture(9));
    });
    assert!(news(&preview).await.is_none(), "over, without more");
    assert_eq!(alice.camera(), YourCamera::Off, "never on in a call");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_preview_nobody_wants_any_more_opens_no_camera(pool: PgPool) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", &engine).await;

    // Closed while the system still asks: a late yes opens nothing.
    let answer = engine.asks();
    let preview = alice.preview_camera(PANE);
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(preview);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _ = answer.send(true);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(engine.previews(), (0, false));

    // No: said as that.
    let answer = engine.asks();
    let preview = alice.preview_camera(PANE);
    answer.send(false).unwrap();
    assert_eq!(ended(news(&preview).await), PreviewEnd::Denied);
    assert!(news(&preview).await.is_none(), "the last news");
    assert_eq!(engine.previews(), (0, false));

    // Unplugged: over, and it doesn't come back.
    let preview = alice.preview_camera(PANE);
    assert!(eventually(T, || async { engine.previews() == (1, true) }).await);
    engine.preview(0, |p| {
        (p.events).send(CallEvent::CameraEnded(CaptureEnd::SourceClosed));
    });
    assert_eq!(ended(news(&preview).await), PreviewEnd::SourceClosed);
    preview.close().await;
    assert_eq!(engine.previews(), (1, false));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_camera_in_a_call_ends_the_preview_and_opens_as_you_chose(pool: PgPool) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", &engine).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    alice.change_camera_settings(|s| s.quality = CameraQuality::DataSaver);

    let preview = alice.preview_camera(PANE);
    assert!(eventually(T, || async { engine.previews() == (1, true) }).await);
    assert_eq!(
        alice.camera(),
        YourCamera::Off,
        "a preview isn't a camera on"
    );
    assert!(!alice.voice_in(room).iter().any(|s| s.camera));

    alice.start_camera().await.unwrap();
    assert_eq!(ended(news(&preview).await), PreviewEnd::InCall);
    preview.close().await;
    assert_eq!(engine.previews(), (1, false));
    engine.with(0, |c| {
        assert_eq!(c.setups.len(), 1);
        assert_eq!(c.setups[0].quality, CameraQuality::DataSaver);
    });
    // And none opens beside it.
    let beside = alice.preview_camera(PANE);
    assert_eq!(ended(news(&beside).await), PreviewEnd::InCall);
    assert_eq!(engine.previews().0, 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_camera_is_received_while_others_cameras_dont_show(pool: PgPool) {
    let env = env(pool, 12).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    join(&bob, room).await;
    bob.start_camera().await.unwrap();
    assert!(shows_camera(&alice, room, env.s.bob, true).await);
    alice.show_cameras(CameraView::Tiles(TileSizes::all(TILE)));
    let received = || async { on_alice.receives(0, env.s.bob).is_some() };
    assert!(eventually(T, received).await);

    alice.change_camera_settings(|s| s.show_others = false);
    let gone = || async { on_alice.receives(0, env.s.bob).is_none() };
    assert!(eventually(T, gone).await, "at once");
    alice.change_camera_settings(|s| s.show_others = true);
    assert!(eventually(T, received).await, "and back");
}

/// The camera's light may be on until it's closed: nobody is told it's off before. The
/// rest of the call doesn't wait for that.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_camera_is_turning_off_until_its_closed_and_the_call_goes_on(pool: PgPool) {
    let env = env(pool, 12).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    join(&bob, room).await;
    alice.start_camera().await.unwrap();
    assert!(shows_camera(&bob, room, env.s.alice, true).await);

    let closed = on_alice.closes_slowly();
    let stopping = tokio::spawn({
        let alice = alice.clone();
        async move { alice.stop_camera().await }
    });
    let turning_off = || async { alice.camera() == YourCamera::Stopping };
    assert!(eventually(T, turning_off).await);
    assert!(
        shows_camera(&bob, room, env.s.alice, false).await,
        "others see it off at once"
    );
    alice.set_self_mute(true).await.unwrap();
    let muted = || async { on_alice.with(0, |c| c.controls.is_some_and(|c| !c.send)) };
    assert!(eventually(T, muted).await, "mute doesn't wait for it");
    assert_eq!(alice.start_camera().await, Err(CameraError::Busy));
    assert_eq!(alice.camera(), YourCamera::Stopping);
    assert!(!stopping.is_finished());

    closed.send(()).unwrap();
    tokio::time::timeout(T, stopping).await.unwrap().unwrap();
    assert_eq!(alice.camera(), YourCamera::Stopped(CameraStop::You));
    alice.start_camera().await.unwrap();

    // Leaving doesn't wait either, and still says nothing too soon.
    let closed = on_alice.closes_slowly();
    alice.leave_voice().await.unwrap();
    assert!(eventually(T, || async { alice.call_state() == CallState::Idle }).await);
    assert_eq!(alice.camera(), YourCamera::Stopping);
    closed.send(()).unwrap();
    let off = || async { alice.camera() == YourCamera::Stopped(CameraStop::Left) };
    assert!(eventually(T, off).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_you_block_goes_from_the_screen_at_once(pool: PgPool) {
    let env = env(pool, 12).await;
    let (on_alice, on_bob) = (
        Arc::new(FakeEngine::default()),
        Arc::new(FakeEngine::default()),
    );
    let alice = device(&env, "alice", &on_alice).await;
    let bob = device(&env, "bob", &on_bob).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;
    join(&bob, room).await;
    bob.start_camera().await.unwrap();
    alice.show_cameras(CameraView::Tiles(TileSizes::all(TILE)));
    let received = || async { on_alice.receives(0, env.s.bob).is_some() };
    assert!(eventually(T, received).await);

    alice.block(env.s.bob).await.unwrap();
    let gone = || async { on_alice.receives(0, env.s.bob).is_none() };
    assert!(eventually(Duration::from_secs(1), gone).await);
}

/// Not even the system's question, though the call was told of the ask before the word to
/// turn it off.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_camera_taken_back_at_once_isnt_asked_for(pool: PgPool) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", &engine).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;

    let _answer = engine.asks();
    let asked = alice.start_camera();
    alice.stop_camera().await;
    assert_eq!(asked.await, Err(CameraError::Stopped));
    assert_eq!(alice.camera(), YourCamera::Stopped(CameraStop::You));
    let unasked = engine.asking.lock().unwrap().is_some();
    assert!(unasked, "nobody was asked");
}

/// How your camera was asked for, and how far that got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// This very moment.
    JustNow,
    /// The system's question is up.
    Question,
    /// It's up for the second time: they said no first.
    AfterANo,
    /// The camera is opening.
    Opening,
    On,
    /// In a call, while a preview's camera is still closing.
    FromPreview,
    /// For a preview alone, its question up.
    PreviewQuestion,
    PreviewOpening,
    Preview,
    /// The preview is going over to another camera.
    PreviewSwitching,
}

/// What puts it off again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Off {
    You,
    Left,
    JoinedAnother,
    /// Your seat went to another device of yours.
    Moved,
    CallLost,
    /// The camera itself is gone.
    Unplugged,
    SignedOut,
    Quit,
}

/// What's still to come of an ask: the person's yes, a camera that opens, and the preview
/// it was for.
#[derive(Default)]
struct ToCome {
    answer: Option<oneshot::Sender<bool>>,
    opens: Option<oneshot::Sender<()>>,
    preview: Option<CameraPreview>,
}

/// Ask for `alice`'s camera so.
async fn ask(alice: &ClientHandle, engine: &FakeEngine, asked: Asked) -> ToCome {
    let start = || drop(tokio::spawn(alice.start_camera()));
    let starting = || async { alice.camera() == YourCamera::Starting };
    let before = engine.cameras_started();
    let started = || async { engine.cameras_started() > before };
    let mut to_come = ToCome::default();
    match asked {
        Asked::JustNow => start(),
        Asked::Question => {
            to_come.answer = Some(engine.asks());
            start();
            assert!(eventually(T, starting).await);
        }
        Asked::AfterANo => {
            engine.asks().send(false).unwrap();
            assert_eq!(alice.start_camera().await, Err(CameraError::Denied));
            to_come.answer = Some(engine.asks());
            start();
            assert!(eventually(T, starting).await);
        }
        Asked::Opening => {
            to_come.opens = Some(engine.opens_slowly());
            start();
            assert!(eventually(T, started).await);
        }
        Asked::On => alice.start_camera().await.unwrap(),
        Asked::FromPreview => {
            let preview = alice.preview_camera(PANE);
            assert!(eventually(T, started).await);
            // As the app does: it closes meanwhile.
            drop(preview.close());
            start();
        }
        Asked::PreviewQuestion => {
            to_come.answer = Some(engine.asks());
            to_come.preview = Some(alice.preview_camera(PANE));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Asked::PreviewOpening => {
            to_come.opens = Some(engine.opens_slowly());
            to_come.preview = Some(alice.preview_camera(PANE));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Asked::Preview | Asked::PreviewSwitching => {
            to_come.preview = Some(alice.preview_camera(PANE));
            assert!(eventually(T, started).await);
            if asked == Asked::PreviewSwitching {
                alice.change_camera_settings(|settings| {
                    settings.camera = Some(ChosenCamera {
                        id: "2".into(),
                        name: "Desk".into(),
                    });
                });
            }
        }
    }
    to_come
}

/// Off means off, however the camera was asked for, wherever that got to and whatever puts
/// it off: whatever is still under way then opens none.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn off_means_off_wherever_asking_for_the_camera_got_to(pool: PgPool) {
    use Asked::*;
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let mut alice = device(&env, "alice", &engine).await;
    let elsewhere = {
        let config = ClientConfig {
            call_engine: Some(Arc::new(FakeEngine::default())),
            ..env.config(env.origin(), "alice's laptop")
        };
        ClientHandle::login(config, "alice", support::PW, None)
            .await
            .unwrap()
    };
    let (room, other) = (lounge(&env, &alice).await, {
        let (name, voice) = ("den", ChannelMedium::Voice);
        let made = alice.create_channel(env.s.ws_a, name, ChannelKind::Public, voice);
        made.await.unwrap()
    });
    let in_call = [JustNow, Question, AfterANo, Opening, On, FromPreview];
    let alone = [PreviewQuestion, PreviewOpening, Preview, PreviewSwitching];
    let ends_a_call = [
        Off::You,
        Off::Left,
        Off::JoinedAnother,
        Off::Moved,
        Off::CallLost,
        Off::SignedOut,
        Off::Quit,
    ];
    // A preview has no call to go with; the app closes one it opened in a call.
    let ends_a_preview = [Off::You, Off::SignedOut, Off::Quit];
    let pairs = in_call
        .iter()
        .flat_map(|asked| ends_a_call.iter().map(move |off| (*asked, *off)))
        .chain(
            (alone.iter()).flat_map(|asked| ends_a_preview.iter().map(move |off| (*asked, *off))),
        )
        // Only one that is open can go.
        .chain([On, Preview].map(|asked| (asked, Off::Unplugged)));
    for (asked, off) in pairs {
        join(&alice, room).await;
        let to_come = ask(&alice, &engine, asked).await;
        let before = engine.cameras_started();
        let mut gone = false;
        match off {
            Off::You => {
                let closed = to_come.preview.as_ref().map(CameraPreview::close);
                let stopped = tokio::time::timeout(T, alice.stop_camera()).await;
                assert!(stopped.is_ok(), "{asked:?}: still turning off");
                if let Some(closed) = closed.filter(|_| to_come.opens.is_none()) {
                    closed.await;
                }
            }
            Off::Left => alice.leave_voice().await.unwrap(),
            Off::JoinedAnother => join(&alice, other).await,
            Off::Moved => join(&elsewhere, room).await,
            Off::CallLost => engine.report(engine.placed() - 1, CallEvent::Ended(CallEnd::Lost)),
            Off::Unplugged => {
                let ended = CallEvent::CameraEnded(CaptureEnd::SourceClosed);
                match &to_come.preview {
                    Some(_) => engine.preview(engine.previews().0 - 1, |p| p.events.send(ended)),
                    None => engine.report(engine.placed() - 1, ended),
                }
            }
            Off::SignedOut => {
                alice.clone().logout().await.unwrap();
                gone = true;
            }
            Off::Quit => {
                alice.clone().shutdown().await;
                gone = true;
            }
        }
        // Whoever was asked says yes now, and what was opening may open.
        let _ = to_come.answer.map(|answer| answer.send(true));
        let _ = to_come.opens.map(|opens| opens.send(()));
        let off_now = || async {
            // Said to be off too, not turning off for good.
            !engine.camera_open()
                && matches!(alice.camera(), YourCamera::Off | YourCamera::Stopped(_))
        };
        assert!(eventually(T, off_now).await, "{asked:?}, then {off:?}");
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(off_now().await, "{asked:?}, then {off:?}: it came back");
        if matches!(asked, Question | AfterANo | PreviewQuestion) {
            let started = engine.cameras_started();
            assert_eq!(started, before, "{asked:?}, then {off:?}: asked for after");
        }
        drop(to_come.preview);
        // For the next pair: no leftovers, and alice here again.
        engine.asking.lock().unwrap().take();
        engine.opening.lock().unwrap().take();
        if gone {
            alice = device(&env, "alice", &engine).await;
        } else {
            alice.change_camera_settings(|settings| settings.camera = None);
        }
    }
}

/// The server may take its time to answer, or never do.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_ends_the_call_and_the_camera_before_the_server_answers(pool: PgPool) {
    let env = env(pool, 12).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    for previewing in [false, true] {
        let alice = device_via(&env, origin.clone(), "alice", &engine).await;
        if previewing {
            let preview = alice.preview_camera(PANE);
            let open = || async { engine.previews().1 };
            assert!(eventually(T, open).await);
            // Held on to, as a window still there would.
            std::mem::forget(preview);
        } else {
            let room = lounge(&env, &alice).await;
            join(&alice, room).await;
            alice.start_camera().await.unwrap();
        }
        assert!(engine.camera_open());

        proxy.set_holding_downstream(true);
        let signing_out = tokio::spawn(alice.clone().logout());
        let ended = || async {
            let in_a_call = engine.calls.lock().unwrap().iter().any(|c| !c.hung_up);
            !engine.camera_open() && !in_a_call
        };
        assert!(eventually(Duration::from_secs(2), ended).await);
        assert_ne!(alice.start_camera().await, Ok(()), "nor on again");
        assert!(!signing_out.is_finished(), "the server hasn't answered");
        proxy.set_holding_downstream(false);
        signing_out.await.unwrap().unwrap();
    }
}

/// With "System default" chosen, that may be another camera by the time you turn yours on.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn turning_the_camera_on_from_the_preview_opens_the_one_you_saw(pool: PgPool) {
    let env = env(pool, 12).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", &engine).await;
    let room = lounge(&env, &alice).await;
    join(&alice, room).await;

    let preview = alice.preview_camera(PANE);
    let open = || async { engine.previews().1 };
    assert!(eventually(T, open).await);
    engine.preview(0, |p| p.frames.send(picture(8)));
    let of = shown(news(&preview).await, 8);
    assert_eq!(alice.camera_settings().camera, None);
    alice.start_camera_as_shown(&of).await.unwrap();
    let opened = engine.with(0, |c| c.setups[0].camera.clone());
    assert_eq!(opened, Some(lid()));
}
