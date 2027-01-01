//! What a pass lets you publish, as a real LiveKit enforces it (M2b slice 1): a screen
//! share needs a pass that lists it, a pass is for its one room, and someone taken out
//! can't come back with the pass they hold to share. What's on already ends when they may no
//! longer send it (T105). No capture: a share is a video track that gets black frames, or
//! none, which is enough for LiveKit to accept or refuse it.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use livekit::webrtc::video_stream::native::NativeVideoStream;
use support::{LiveKitEnv, T, eventually, livekit};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{Credential, MaySend, MediaBackend, Occupant, Pass};

const SPEAK: &[MediaSource] = &[MediaSource::Microphone];
const SPEAK_AND_SHARE: &[MediaSource] = &[
    MediaSource::Microphone,
    MediaSource::ScreenShare,
    MediaSource::ScreenShareAudio,
];

const SIZE: VideoResolution = VideoResolution {
    width: 640,
    height: 360,
};

/// `env`'s LiveKit as YAPP's server speaks to it.
fn media(env: &LiveKitEnv) -> LiveKit {
    LiveKit::new(LiveKitConfig {
        public_url: env.url.clone(),
        api_url: env.api_url.clone(),
        api_key: env.key.clone(),
        api_secret: ApiSecret::new(env.secret.clone()),
    })
    .unwrap()
}

/// A pass for `user` into `channel`'s room, to send `sources`.
fn pass(media: &LiveKit, user: UserId, channel: ChannelId, sources: &[MediaSource]) -> Credential {
    let now = OffsetDateTime::now_utc();
    media.admit(&Pass {
        user,
        channel,
        not_before: now - time::Duration::seconds(5),
        expires_at: now + time::Duration::minutes(5),
        sources: sources.to_vec(),
    })
}

async fn publish(
    room: &Room,
    track: LocalTrack,
    source: TrackSource,
) -> RoomResult<LocalTrackPublication> {
    let options = TrackPublishOptions {
        source,
        simulcast: false,
        ..Default::default()
    };
    let me = room.local_participant();
    tokio::time::timeout(T, me.publish_track(track, options))
        .await
        .expect("LiveKit answers the publication")
}

/// Publish `video` as `room`'s local participant.
async fn show(
    room: &Room,
    video: &NativeVideoSource,
    source: TrackSource,
) -> RoomResult<LocalTrackPublication> {
    let video = RtcVideoSource::Native(video.clone());
    let track = LocalVideoTrack::create_video_track("picture", video);
    publish(room, LocalTrack::Video(track), source).await
}

/// Publish a screen share (with no frames) as `room`'s local participant.
async fn share_screen(room: &Room) -> RoomResult<LocalTrackPublication> {
    show(
        room,
        &NativeVideoSource::new(SIZE, true),
        TrackSource::Screenshare,
    )
    .await
}

#[tokio::test]
async fn livekit_carries_a_share_only_with_a_pass_that_allows_it() {
    let Some(env) = livekit() else { return };
    let _one = crate::one_call().await;
    let media = media(&env);
    let pass = |user, channel, sources| pass(&media, user, channel, sources);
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

/// Someone's microphone, share and camera are on when only some roles may share and show
/// themselves: those two end for whoever watches, whatever the sender's app does, and the
/// microphone's track goes on as it was.
#[tokio::test]
async fn a_share_and_a_camera_already_on_end_and_the_microphone_goes_on() {
    let Some(env) = livekit() else { return };
    let _one = crate::one_call().await;
    let media = media(&env);
    let (bob, lounge) = (UserId::new(), ChannelId::new());
    let all = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
        MediaSource::Camera,
    ];
    let watching = pass(&media, UserId::new(), lounge, SPEAK);
    let sending = pass(&media, bob, lounge, &all);
    let connect = async |pass: &Credential| {
        let connected = Room::connect(&pass.url, &pass.token, RoomOptions::default());
        connected.await.expect("LiveKit lets them in")
    };
    let (watcher, mut seen) = connect(&watching).await;
    let (room, _events) = connect(&sending).await;

    let source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 100);
    let track = LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(source));
    let mic = publish(&room, LocalTrack::Audio(track), TrackSource::Microphone).await;
    let mic = mic.expect("his microphone").sid();
    let (screen, camera) = (
        NativeVideoSource::new(SIZE, true),
        NativeVideoSource::new(SIZE, false),
    );
    show(&room, &screen, TrackSource::Screenshare)
        .await
        .unwrap();
    show(&room, &camera, TrackSource::Camera).await.unwrap();
    // His app goes on sending, as one that doesn't listen to the server would.
    let sends = tokio::spawn(async move {
        loop {
            for to in [&screen, &camera] {
                let buffer = I420Buffer::new_black(SIZE.width, SIZE.height);
                to.capture_frame(&VideoFrame::new(VideoRotation::VideoRotation0, buffer));
            }
            tokio::time::sleep(Duration::from_millis(66)).await;
        }
    });

    // What the watcher gets: pictures, and which of his tracks were taken away.
    let pictures = [TrackSource::Screenshare, TrackSource::Camera]
        .map(|source| (source, Arc::new(AtomicU64::new(0))));
    let counts = pictures.clone();
    let gone = Arc::new(std::sync::Mutex::new(Vec::new()));
    let taken = gone.clone();
    let watches = tokio::spawn(async move {
        while let Some(event) = seen.recv().await {
            match event {
                RoomEvent::TrackSubscribed {
                    track: RemoteTrack::Video(track),
                    publication,
                    ..
                } => {
                    let count = counts.iter().find(|(s, _)| *s == publication.source());
                    let count = count.expect("a share or a camera").1.clone();
                    let mut frames = NativeVideoStream::new(track.rtc_track());
                    tokio::spawn(async move {
                        while frames.next().await.is_some() {
                            count.fetch_add(1, Ordering::Relaxed);
                        }
                    });
                }
                RoomEvent::TrackUnpublished { publication, .. } => {
                    taken.lock().unwrap().push(publication.source());
                }
                _ => {}
            }
        }
    });
    let so_far = || [0, 1].map(|i| pictures[i].1.load(Ordering::Relaxed));
    assert!(
        eventually(async || so_far().iter().all(|n| *n > 5)).await,
        "both are seen: {:?}",
        so_far()
    );

    let who = Occupant::of(bob, lounge);
    let only_mic = MaySend {
        sources: SPEAK.to_vec(),
        data: false,
    };
    let narrowed = std::time::Instant::now();
    assert!(media.restrict(&who, &only_mic).await.unwrap().is_some());
    assert!(eventually(async || gone.lock().unwrap().len() == 2).await);
    eprintln!("both gone for the watcher {:?} after", narrowed.elapsed());
    let which = |s: &TrackSource| *s as i32;
    let ended: BTreeSet<i32> = gone.lock().unwrap().iter().map(which).collect();
    let expected = [TrackSource::Screenshare, TrackSource::Camera];
    assert_eq!(ended, expected.iter().map(which).collect());
    // No picture comes any more, though his app still sends them.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let then = so_far();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(so_far(), then);
    // Same connection, same microphone track.
    let him = watcher.remote_participants();
    let him = him.values().next().expect("he's still there");
    let left: Vec<TrackSid> = him.track_publications().into_keys().collect();
    assert_eq!(left, [mic]);
    // Nor can he put either on again.
    let refused = share_screen(&room).await.unwrap_err().to_string();
    assert!(refused.contains("NOT_ALLOWED"), "{refused}");

    sends.abort();
    watches.abort();
    for room in [room, watcher] {
        room.close().await.ok();
    }
}
