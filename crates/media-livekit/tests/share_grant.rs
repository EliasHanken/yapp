//! What a pass lets you publish, as a real LiveKit enforces it (M2b slice 1): a screen
//! share needs a pass that lists it, a pass is for its one room, and someone taken out
//! can't come back with the pass they hold to share. No capture: the share is a video
//! track that never gets a frame, which is enough for LiveKit to accept or refuse it.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use support::{T, livekit};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{Credential, MediaBackend, Occupant, Pass};

const SPEAK: &[MediaSource] = &[MediaSource::Microphone];
const SPEAK_AND_SHARE: &[MediaSource] = &[
    MediaSource::Microphone,
    MediaSource::ScreenShare,
    MediaSource::ScreenShareAudio,
];

/// Publish a screen share (with no frames) as `room`'s local participant.
async fn share_screen(room: &Room) -> RoomResult<LocalTrackPublication> {
    let resolution = VideoResolution {
        width: 640,
        height: 360,
    };
    let source = NativeVideoSource::new(resolution, true);
    let track = LocalVideoTrack::create_video_track("screen", RtcVideoSource::Native(source));
    let options = TrackPublishOptions {
        source: TrackSource::Screenshare,
        simulcast: false,
        ..Default::default()
    };
    let me = room.local_participant();
    let publishing = me.publish_track(LocalTrack::Video(track), options);
    tokio::time::timeout(T, publishing)
        .await
        .expect("LiveKit answers the publication")
}

#[tokio::test]
async fn livekit_carries_a_share_only_with_a_pass_that_allows_it() {
    let Some(env) = livekit() else { return };
    let media = LiveKit::new(LiveKitConfig {
        public_url: env.url.clone(),
        api_url: env.api_url.clone(),
        api_key: env.key.clone(),
        api_secret: ApiSecret::new(env.secret.clone()),
    })
    .unwrap();
    let pass = |user: UserId, channel: ChannelId, sources: &[MediaSource]| -> Credential {
        let now = OffsetDateTime::now_utc();
        media.admit(&Pass {
            user,
            channel,
            not_before: now - time::Duration::seconds(5),
            expires_at: now + time::Duration::minutes(5),
            sources: sources.to_vec(),
        })
    };
    let (lounge, den) = (ChannelId::new(), ChannelId::new());

    let speaker = pass(UserId::new(), lounge, SPEAK);
    let (speaking, _events) = Room::connect(&speaker.url, &speaker.token, RoomOptions::default())
        .await
        .unwrap();
    let refused = share_screen(&speaking).await.unwrap_err().to_string();
    assert!(
        refused.contains("NOT_ALLOWED"),
        "a pass without sharing can't publish a screen share: {refused}"
    );

    let alice = UserId::new();
    let sharer = pass(alice, lounge, SPEAK_AND_SHARE);
    let (sharing, _events) = Room::connect(&sharer.url, &sharer.token, RoomOptions::default())
        .await
        .unwrap();
    assert_eq!(
        sharing.name(),
        lounge.to_string(),
        "the pass is for its own room"
    );
    let shared = share_screen(&sharing)
        .await
        .expect("a pass with sharing may");
    assert_eq!(shared.source(), TrackSource::Screenshare);
    let elsewhere = pass(UserId::new(), den, SPEAK_AND_SHARE);
    let (in_den, _events) = Room::connect(&elsewhere.url, &elsewhere.token, RoomOptions::default())
        .await
        .unwrap();
    assert_eq!(in_den.name(), den.to_string(), "and only that one");

    // Taken out (the seat ended, or access went): LiveKit voids the passes they hold,
    // so they can't come back to share with one.
    media.evict(&Occupant::of(alice, lounge)).await.unwrap();
    let back = Room::connect(&sharer.url, &sharer.token, RoomOptions::default()).await;
    assert!(back.is_err(), "the voided pass doesn't get alice back in");

    for room in [speaking, sharing, in_den] {
        room.close().await.ok();
    }
}
