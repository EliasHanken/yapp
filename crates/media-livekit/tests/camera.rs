//! Camera through our server and a real LiveKit (camera plan slice 3): a generated
//! camera ([`yapp_media_livekit::capture::TestCamera`]) goes out in three layers, others
//! receive it without a click at the size they draw it, a paused one costs them nothing,
//! turning it off leaves nothing published, and LiveKit refuses a camera from a pass
//! that doesn't list one.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header. The tests here run
//! one at a time: the first one's server takes out everyone in the LiveKit who has no
//! seat with it, the other test's people too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use sqlx::PgPool;
use support::{Stack, T, eventually, livekit};
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    CameraEffect, CameraView, ShareVideo, TileSize, TileSizes, YourCamera,
};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::{MediaBackend, Pass};

static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const TILE: TileSize = TileSize {
    width: 320,
    height: 180,
};
const BIG: TileSize = TileSize {
    width: 1280,
    height: 720,
};

/// The video `c` receives of `user`'s camera, as last measured.
fn received(c: &ClientHandle, user: UserId) -> Option<ShareVideo> {
    let stats = c.call_stats()?;
    stats
        .cameras
        .iter()
        .find(|s| s.user == user)
        .map(|s| s.video)
}

/// Whether a frame `width` wide of `user`'s camera reaches `c` within the usual wait.
async fn a_frame_this_wide(c: &ClientHandle, user: UserId, width: u32) -> bool {
    eventually(|| {
        let wide = c.camera_frame(user).is_some_and(|f| f.width == width);
        async move { wide }
    })
    .await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_camera_reaches_others_at_the_size_they_draw_and_costs_nothing_paused(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let stack = Stack::start(pool, &lk).await;
    let (alice, bob) = (
        stack.sign_in("alice", 440.0).await,
        stack.sign_in("bob", 660.0).await,
    );
    let lounge = stack.everyone_joins(&alice, &[&alice, &bob]).await;
    bob.client
        .show_cameras(CameraView::Tiles(TileSizes::all(TILE)));
    assert!(alice.client.camera_available());
    // This is about the sizes sent: on a slow computer, and in any unoptimised build, an
    // effect sends a smaller picture.
    alice.client.set_camera_effect(CameraEffect::None);
    alice.client.start_camera().await.unwrap();
    assert_eq!(alice.client.camera(), YourCamera::On);

    assert!(
        a_frame_this_wide(&bob.client, alice.id, TILE.width).await,
        "a small tile gets the 180p layer: {:?}",
        bob.client.call_stats()
    );
    bob.client.show_cameras(CameraView::Enlarged(alice.id, BIG));
    assert!(
        a_frame_this_wide(&bob.client, alice.id, BIG.width).await,
        "enlarged, the full 720p: {:?}",
        bob.client.call_stats()
    );

    let flowing = || async {
        received(&bob.client, alice.id).is_some_and(|v| v.bitrate.is_some_and(|b| b > 0))
    };
    assert!(
        eventually(flowing).await,
        "measured: {:?}",
        bob.client.call_stats()
    );

    // Paused: still subscribed, but the media server sends nothing.
    bob.client.show_cameras(CameraView::Hidden);
    let nothing =
        || async { received(&bob.client, alice.id).is_some_and(|v| v.bitrate == Some(0)) };
    assert!(
        eventually(nothing).await,
        "a paused camera costs not a byte: {:?}",
        received(&bob.client, alice.id)
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        received(&bob.client, alice.id).and_then(|v| v.bitrate),
        Some(0)
    );

    alice.client.stop_camera().await;
    let room = lounge.to_string();
    let gone = || async {
        let published = stack.media.published(&room).await.unwrap();
        !published.iter().any(|(_, source)| source == "CAMERA")
    };
    assert!(eventually(gone).await, "nothing left published");
    stack.shutdown(vec![alice, bob]).await;
}

#[tokio::test]
async fn livekit_carries_a_camera_only_with_a_pass_that_allows_it() {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let media =
        yapp_server::media::livekit::LiveKit::new(yapp_server::media::livekit::LiveKitConfig {
            public_url: lk.url.clone(),
            api_url: lk.api_url.clone(),
            api_key: lk.key.clone(),
            api_secret: yapp_server::media::livekit::ApiSecret::new(lk.secret.clone()),
        })
        .unwrap();
    let now = OffsetDateTime::now_utc();
    let pass = |sources: &[MediaSource]| {
        media.admit(&Pass {
            user: UserId::new(),
            channel: ChannelId::new(),
            not_before: now - time::Duration::seconds(5),
            expires_at: now + time::Duration::minutes(5),
            sources: sources.to_vec(),
        })
    };
    let publish_camera = async |room: &Room| {
        let resolution = VideoResolution {
            width: 640,
            height: 360,
        };
        let source = NativeVideoSource::new(resolution, false);
        let track = LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source));
        let options = TrackPublishOptions {
            source: TrackSource::Camera,
            ..Default::default()
        };
        let me = room.local_participant();
        let publishing = me.publish_track(LocalTrack::Video(track), options);
        tokio::time::timeout(T, publishing)
            .await
            .expect("LiveKit answers")
    };

    let speaker = pass(&[MediaSource::Microphone]);
    let (speaking, _events) = Room::connect(&speaker.url, &speaker.token, RoomOptions::default())
        .await
        .unwrap();
    let refused = publish_camera(&speaking).await.unwrap_err().to_string();
    assert!(
        refused.contains("NOT_ALLOWED"),
        "no camera in the pass: {refused}"
    );

    let seen = pass(&[MediaSource::Microphone, MediaSource::Camera]);
    let (seeing, _events) = Room::connect(&seen.url, &seen.token, RoomOptions::default())
        .await
        .unwrap();
    publish_camera(&seeing)
        .await
        .expect("a pass with a camera may");
    for room in [speaking, seeing] {
        room.close().await.ok();
    }
}
