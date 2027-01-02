//! Which of a camera's layers comes to you, when it's said before the track is here. Against
//! a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).
//!
//! What a test can go by is the size asked for, not how wide the pictures come: a busy
//! sender makes every layer smaller, and LiveKit sends another layer while the one asked for
//! has no packets.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::webrtc::video_stream::native::NativeVideoStream;
use yapp_client_core::call::NoiseSuppression;
use yapp_domain::ChannelId;

use super::reconnect_tests::{Placed, T, Turn, pass, placed_through, turn};
use super::relay::Relay;
use super::*;
use crate::share::watch::{Drawn, ask, ask_keyframe, repair, tracks_of};
use crate::{Headless, Pace};

const TILE: TileSize = TileSize {
    width: 320,
    height: 180,
};
const BIG: TileSize = TileSize {
    width: 1280,
    height: 720,
};

fn silent() -> Headless {
    Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    }
}

/// The layer a tile gets, as LiveKit numbers them.
const SMALLEST: u64 = 0;

/// Someone in `channel` with their camera on, and their identity. LiveKit's signalling is at
/// `url` for them, if it's said.
async fn on_camera(channel: ChannelId, url: Option<&str>) -> Option<(Turn, Placed, String)> {
    let turn = turn().await;
    let ada = placed_through(url, channel, silent()).await?;
    ada.call.start_camera(CameraSetup::default()).await.unwrap();
    let identity = ada.call.room.local_participant().identity().to_string();
    Some((turn, ada, identity))
}

/// Their camera in `room`, once it's known there.
async fn camera_in(room: &Room, identity: &str) -> RemoteTrackPublication {
    let looking = async {
        loop {
            if let Some(camera) = tracks_of(room, identity, TrackSource::Camera).pop() {
                return camera;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(T, looking).await.expect("published")
}

/// Asked for in a room of its own, so that nothing says the exact size once it's here. How
/// wide the pictures come doesn't tell it: a busy sender halves them all. LiveKit itself does: it
/// tells the sender which layers somebody wants. It says all of them as the track is asked for,
/// and only the small one once it sends you that and no other.
#[tokio::test(flavor = "multi_thread")]
async fn livekit_keeps_the_layer_said_before_the_track_is_here() {
    let channel = ChannelId::new();
    let Some(relay) = Relay::start().await else {
        return;
    };
    let (_turn, ada, who) = on_camera(channel, Some(&relay.url)).await.unwrap();
    let pass = pass(&ada.media, channel, &[]);
    let (you, _events) = Room::connect(&relay.url, &pass.token, room_options())
        .await
        .unwrap();
    let camera = camera_in(&you, &who).await;
    ask(&camera, Some(TrackDimension(TILE.width, TILE.height)));

    let only_small = async {
        let video = loop {
            if let Some(RemoteTrack::Video(video)) = camera.track() {
                break video;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        // What was said before the first picture was said before the track was asked for.
        let mut frames = NativeVideoStream::new(video.rtc_track());
        frames.next().await.expect("a picture");
        while relay.layers().last() != Some(&vec![SMALLEST]) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let kept = tokio::time::timeout(T, only_small).await.is_ok();
    assert!(kept, "these layers were wanted: {:?}", relay.layers());
    // Nobody said the size once it was here, which would bring the small one too.
    assert_eq!(relay.sizes(), []);
    you.close().await.ok();
    Box::new(ada.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resized_while_its_on_its_way_a_camera_ends_at_the_new_size() {
    let channel = ChannelId::new();
    let Some((_turn, ada, who)) = on_camera(channel, None).await else {
        return;
    };
    let relay = Relay::start().await.unwrap();
    let you = placed_through(Some(&relay.url), channel, silent())
        .await
        .unwrap();
    let camera = camera_in(&you.call.room, &who).await;
    let width = Arc::new(Mutex::new(0));
    let frames = ShareFrames::new({
        let width = width.clone();
        move |frame| *width.lock().unwrap() = frame.width
    });
    you.call.watch_camera(&who, TILE, frames);
    you.call.resize_camera(&who, BIG);
    assert!(!camera.is_subscribed(), "it was here before the resize");
    you.wait(|_| *width.lock().unwrap() > TILE.width).await;
    // Nothing said earlier takes it back.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(relay.sizes().last(), Some(&(BIG.width, BIG.height)));
    Box::new(you.call).hang_up().await;
    Box::new(ada.call).hang_up().await;
}

/// Two calls, `you` watching `ada`'s camera small, once `ada` has muted: the SDK then holds
/// the size the camera is sent at, not the one asked for. What the app says of the camera by
/// itself from here on mustn't ask for that one.
struct Small {
    _turn: Turn,
    ada: Placed,
    you: Placed,
    /// What `you` say to LiveKit goes through here.
    relay: Relay,
    who: String,
    camera: RemoteTrackPublication,
    drawn: Drawn,
}

impl Small {
    async fn once_muted() -> Option<Small> {
        let channel = ChannelId::new();
        let (_turn, ada, who) = on_camera(channel, None).await?;
        let relay = Relay::start().await?;
        let you = placed_through(Some(&relay.url), channel, silent()).await?;
        let camera = camera_in(&you.call.room, &who).await;
        let came = Arc::new(AtomicBool::new(false));
        let frames = ShareFrames::new({
            let came = came.clone();
            move |_| came.store(true, Ordering::SeqCst)
        });
        you.call.watch_camera(&who, TILE, frames);
        you.wait(|_| came.load(Ordering::SeqCst)).await;

        ada.call.apply(CallControls {
            send: false,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
            quieter_shares: false,
        });
        let as_sent = TrackDimension(BIG.width, BIG.height);
        you.wait(|_| camera.dimension() == as_sent).await;
        Some(Small {
            _turn,
            ada,
            you,
            relay,
            who,
            camera,
            drawn: Drawn::new(TrackDimension(TILE.width, TILE.height)),
        })
    }

    /// The sizes LiveKit is asked for while the app `says` something, and just after.
    async fn asked(&self, says: impl Future<Output = ()>) -> Vec<(u32, u32)> {
        // What was said of the camera as it came is through by then.
        tokio::time::sleep(SETTLED).await;
        let before = self.relay.sizes().len();
        says.await;
        self.you.wait(|_| self.relay.sizes().len() > before).await;
        // The SDK says each thing in a task of its own.
        tokio::time::sleep(SETTLED).await;
        self.relay.sizes().split_off(before)
    }

    async fn hang_up(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.ada.call).hang_up().await;
    }
}

/// Longer than what is said takes to be sent, on a busy machine too.
const SETTLED: Duration = Duration::from_secs(2);

#[tokio::test(flavor = "multi_thread")]
async fn a_small_camera_stays_small_with_repairs() {
    let Some(small) = Small::once_muted().await else {
        return;
    };
    let says = async { repair(&small.camera, true, Some(&small.drawn)) };
    let asked = small.asked(says).await;
    let tile = |size: &(u32, u32)| *size == (TILE.width, TILE.height);
    assert!(asked.iter().all(tile), "{asked:?}");
    small.hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_camera_ends_small_after_a_key_frame_is_asked_for() {
    let Some(small) = Small::once_muted().await else {
        return;
    };
    let watched = AtomicBool::new(true);
    let says = ask_keyframe(&small.camera, &watched, Some(&small.drawn));
    let asked = small.asked(says).await;
    assert_eq!(asked.last(), Some(&(TILE.width, TILE.height)), "{asked:?}");
    small.hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_enlarged_as_its_repaired_comes_large() {
    let Some(small) = Small::once_muted().await else {
        return;
    };
    let watched = AtomicBool::new(true);
    let enlarge = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        small.drawn.resize(TrackDimension(BIG.width, BIG.height));
        small.you.call.resize_camera(&small.who, BIG);
    };
    let says = async {
        let ask = ask_keyframe(&small.camera, &watched, Some(&small.drawn));
        tokio::join!(ask, enlarge);
        repair(&small.camera, true, Some(&small.drawn));
    };
    let asked = small.asked(says).await;
    assert_eq!(asked.last(), Some(&(BIG.width, BIG.height)), "{asked:?}");
    small.hang_up().await;
}
