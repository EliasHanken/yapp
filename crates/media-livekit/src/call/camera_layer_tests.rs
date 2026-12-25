//! Which of a camera's layers comes to you, when it's said before the track is here. Against
//! a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::webrtc::video_stream::native::NativeVideoStream;
use yapp_client_core::call::NoiseSuppression;
use yapp_domain::ChannelId;

use super::reconnect_tests::{Placed, T, Turn, pass, placed_in, turn};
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

/// Someone in `channel` with their camera on, and their identity.
async fn on_camera(channel: ChannelId) -> Option<(Turn, Placed, String)> {
    let turn = turn().await;
    let ada = placed_in(channel, silent()).await?;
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

/// Asked for in a room of its own, so that nothing says the exact size once it's here.
#[tokio::test(flavor = "multi_thread")]
async fn livekit_keeps_the_layer_said_before_the_track_is_here() {
    let channel = ChannelId::new();
    let Some((_turn, ada, who)) = on_camera(channel).await else {
        return;
    };
    let pass = pass(&ada.media, channel, &[]);
    let (you, _events) = Room::connect(&pass.url, &pass.token, room_options())
        .await
        .unwrap();
    let camera = camera_in(&you, &who).await;
    ask(&camera, Some(TrackDimension(TILE.width, TILE.height)));

    let mut widths = Vec::new();
    let small = async {
        let video = loop {
            if let Some(RemoteTrack::Video(video)) = camera.track() {
                break video;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let mut frames = NativeVideoStream::new(video.rtc_track());
        while let Some(frame) = frames.next().await {
            let width = frame.buffer.width();
            if widths.last() != Some(&width) {
                widths.push(width);
            }
            if width == TILE.width {
                break;
            }
        }
    };
    let came = tokio::time::timeout(T / 2, small).await.is_ok();
    assert!(came, "only these widths came: {widths:?}");
    you.close().await.ok();
    Box::new(ada.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resized_while_its_on_its_way_a_camera_ends_at_the_new_size() {
    let channel = ChannelId::new();
    let Some((_turn, ada, who)) = on_camera(channel).await else {
        return;
    };
    let you = placed_in(channel, silent()).await.unwrap();
    let camera = camera_in(&you.call.room, &who).await;
    let width = Arc::new(Mutex::new(0));
    let frames = ShareFrames::new({
        let width = width.clone();
        move |frame| *width.lock().unwrap() = frame.width
    });
    you.call.watch_camera(&who, TILE, frames);
    you.call.resize_camera(&who, BIG);
    assert!(!camera.is_subscribed(), "it was here before the resize");
    you.wait(|_| *width.lock().unwrap() == BIG.width).await;
    // Nothing said earlier takes it back.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(*width.lock().unwrap(), BIG.width);
    Box::new(you.call).hang_up().await;
    Box::new(ada.call).hang_up().await;
}

/// Two calls, `you` watching `ada`'s camera small, once `ada` has muted: the SDK then holds
/// the size the camera is sent at, not the one asked for. What the app says of the camera by
/// itself from here on mustn't change which picture comes.
struct Small {
    _turn: Turn,
    ada: Placed,
    you: Placed,
    who: String,
    camera: RemoteTrackPublication,
    drawn: Drawn,
}

/// Longer than LiveKit takes to come to the layer asked for. After a pause it begins with
/// whichever layer's key frame comes first, whatever was asked for.
const COMES_ROUND: Duration = Duration::from_secs(4);
const STAYS: Duration = Duration::from_secs(3);

impl Small {
    async fn once_muted() -> Option<Small> {
        let channel = ChannelId::new();
        let (_turn, ada, who) = on_camera(channel).await?;
        let you = placed_in(channel, silent()).await?;
        let camera = camera_in(&you.call.room, &who).await;
        you.call.watch_camera(&who, TILE, ShareFrames::new(|_| {}));
        let small = Small {
            _turn,
            ada,
            you,
            who,
            camera,
            drawn: Drawn::new(TrackDimension(TILE.width, TILE.height)),
        };
        let widths = small.widths(COMES_ROUND + STAYS).await;
        assert_eq!(widths.last(), Some(&TILE.width), "{widths:?}");

        small.ada.call.apply(CallControls {
            send: false,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
        });
        let as_sent = TrackDimension(BIG.width, BIG.height);
        let told = |_: &Placed| small.camera.dimension() == as_sent;
        small.you.wait(told).await;
        Some(small)
    }

    /// How wide the pictures are that come in the next `time`, each change once.
    async fn widths(&self, time: Duration) -> Vec<u32> {
        let (from, mut widths) = (Instant::now(), Vec::new());
        while from.elapsed() < time {
            let stats = self.you.call.stats().await.unwrap();
            let camera = stats.cameras.iter().find(|c| c.identity == self.who);
            if let Some((width, _)) = camera.and_then(|c| c.video.size)
                && widths.last() != Some(&width)
            {
                widths.push(width);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        widths
    }

    async fn hang_up(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.ada.call).hang_up().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_camera_stays_small_with_repairs() {
    let Some(small) = Small::once_muted().await else {
        return;
    };
    repair(&small.camera, true, Some(&small.drawn));
    let widths = small.widths(COMES_ROUND + STAYS).await;
    assert_eq!(widths, [TILE.width], "never a larger one");
    small.hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_camera_ends_small_after_a_key_frame_is_asked_for() {
    let Some(small) = Small::once_muted().await else {
        return;
    };
    ask_keyframe(&small.camera, &AtomicBool::new(true), Some(&small.drawn)).await;
    small.widths(COMES_ROUND).await;
    let widths = small.widths(STAYS).await;
    assert_eq!(widths, [TILE.width]);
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
    let ask = ask_keyframe(&small.camera, &watched, Some(&small.drawn));
    tokio::join!(ask, enlarge);
    repair(&small.camera, true, Some(&small.drawn));
    small.widths(COMES_ROUND).await;
    let widths = small.widths(STAYS).await;
    assert_eq!(widths, [BIG.width]);
    small.hang_up().await;
}
