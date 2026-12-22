//! Camera rides on the call (camera plan slice 3): you turn it on in the call this device
//! holds, the server is told before anything is sent (and may refuse: the room's cap),
//! others see it on until you turn it off, leave or lose the call, and it never comes
//! back by itself. Others' cameras are received without a click, but only while the app
//! draws them and at the size it draws them.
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
use support::{Env, eventually};
use tokio::sync::oneshot;
use yapp_client_core::call::{
    AudioDeviceLists, BlurStrength, BoxFuture, BuiltinBackground, Call, CallControls, CallEnd,
    CallEngine, CallError, CallEvent, CallEvents, CallState, CameraEffect, CameraEffectFallback,
    CameraError, CameraLook, CameraStop, CameraView, CaptureEnd, Connected, DeviceKind,
    DeviceSelection, MeasuredStats, MediaPass, Picture, ShareFrame, ShareFrames, TileSize,
    YourCamera,
};
use yapp_client_core::{ClientConfig, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, UserId};
use yapp_protocol::http::MediaEngine;
use yapp_server::media::{Credential, MediaBackend, Occupant, Pass, Present};

const T: Duration = Duration::from_secs(10);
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

    fn occupants(&self) -> yapp_server::media::BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async { Ok(Vec::new()) })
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
    /// Times the camera was started, and stopped.
    starts: u32,
    stops: u32,
    /// The cameras it receives now, by identity, at what size.
    watching: HashMap<String, (TileSize, ShareFrames)>,
    events: Option<CallEvents>,
    /// What the call was told to do to the camera's frames, in order.
    looks: Vec<CameraLook>,
}

/// Connects every call at once, has a camera, and records what each call is asked.
#[derive(Debug, Default)]
struct FakeEngine {
    calls: Arc<Mutex<Vec<Placed>>>,
    /// The person's answer to the system's question about the camera, still to come;
    /// `None`: allowed already.
    asking: Mutex<Option<oneshot::Receiver<bool>>>,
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

    fn connect(
        &self,
        _: MediaPass,
        _: CallControls,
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
}

impl FakeCall {
    fn with<R>(&self, f: impl FnOnce(&mut Placed) -> R) -> R {
        f(&mut self.calls.lock().unwrap()[self.index])
    }
}

impl Call for FakeCall {
    fn apply(&self, _: CallControls) {}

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
        Box::pin(async {})
    }

    fn start_camera(&self) -> BoxFuture<'static, Result<(), CallError>> {
        self.with(|c| c.starts += 1);
        Box::pin(async { Ok(()) })
    }

    fn stop_camera(&self) -> BoxFuture<'static, ()> {
        self.with(|c| c.stops += 1);
        Box::pin(async {})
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
        ..support::server_config()
    };
    Env::with_config(pool, config).await
}

/// `user` signed in on their own device, whose calls go to `engine`.
async fn device(env: &Env, user: &str, engine: &Arc<FakeEngine>) -> ClientHandle {
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), user)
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
    let tiles = CameraView::Tiles(TILE);
    bob.show_cameras(tiles);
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
    assert_eq!(alice.camera_effect(), CameraEffect::StrongBlur);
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
        last_look(|l| *l == CameraLook::Blur(BlurStrength::Strong)).await,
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
    alice.stop_camera().await;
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
    assert_eq!(alice.camera_effect(), CameraEffect::YourImage);
    assert!(
        last_look(|l| matches!(l, CameraLook::Image(p) if p.rgb()[..3] == [10, 200, 30])).await,
        "the picture, cropped to fill"
    );
    alice.set_camera_effect(CameraEffect::LightBlur);
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(alice.camera_effect(), CameraEffect::LightBlur, "remembered");
}
