//! What unmuting costs, two ways (M2a slice 3b's microphone-indicator decision): how long
//! after unmuting until the other side hears you again, when muting
//!
//! - mutes the published track (what calls do today), or
//! - unpublishes it, and unmuting publishes a fresh one.
//!
//! A measurement, not a check: it prints the numbers and asserts only that audio comes
//! back. No microphone: the talker sends a tone through `NativeAudioSource`, so this is
//! the network and signalling part of the cost. The device part (libwebrtc restarting
//! capture) can't be measured without a real microphone; see "Microphone indicator" in
//! docs/research/livekit-spike.md.
//!
//! Ignored by default (it takes about 30 s). With a LiveKit running as in tests/calls.rs:
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test -p yapp-media-livekit --test media_livekit mute_cost:: -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use livekit::prelude::*;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::{Headless, SAMPLE_RATE, SAMPLES_PER_FRAME};
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend, Pass};

const ROUNDS: usize = 20;
/// Long enough muted that audio already on its way has drained.
const QUIET: Duration = Duration::from_millis(600);
const T: Duration = Duration::from_secs(10);
const LOUD: u16 = 2_000;

#[tokio::test]
#[ignore = "a measurement: run by hand against a LiveKit (see the header)"]
async fn what_unmuting_costs_with_a_muted_track_and_with_a_new_one() {
    let var = |name: &str| std::env::var(name).expect(name);
    let url = var("YAPP_TEST_LIVEKIT_URL");
    let media = LiveKit::new(LiveKitConfig {
        public_url: url.clone(),
        api_url: url.replacen("ws", "http", 1),
        api_key: var("YAPP_TEST_LIVEKIT_KEY"),
        api_secret: ApiSecret::new(var("YAPP_TEST_LIVEKIT_SECRET")),
    })
    .unwrap();
    let room = ChannelId::new();
    let pass = |user| {
        let now = OffsetDateTime::now_utc();
        media.admit(&Pass {
            user,
            channel: room,
            not_before: now - time::Duration::seconds(5),
            expires_at: now + time::Duration::minutes(5),
            sources: vec![yapp_protocol::share::MediaSource::Microphone],
        })
    };

    // The listener notes when it last heard the tone, from whichever track carries it.
    let last_loud: Arc<Mutex<Option<Instant>>> = Arc::default();
    let listener = pass(UserId::new());
    let (_listener, mut events) =
        Room::connect(&listener.url, &listener.token, RoomOptions::default())
            .await
            .unwrap();
    let ears = tokio::spawn({
        let last_loud = last_loud.clone();
        async move {
            while let Some(event) = events.recv().await {
                if let RoomEvent::TrackSubscribed {
                    track: RemoteTrack::Audio(track),
                    ..
                } = event
                {
                    let last_loud = last_loud.clone();
                    let mut stream =
                        NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
                    tokio::spawn(async move {
                        while let Some(frame) = stream.next().await {
                            if frame.data.iter().any(|s| s.unsigned_abs() > LOUD) {
                                *last_loud.lock().unwrap() = Some(Instant::now());
                            }
                        }
                    });
                }
            }
        }
    });
    // The talker says a steady tone.
    let talker = pass(UserId::new());
    let (talker, _talker_events) =
        Room::connect(&talker.url, &talker.token, RoomOptions::default())
            .await
            .unwrap();
    let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let mouth = tokio::spawn({
        let source = source.clone();
        let tone = Headless::tone(440.0);
        async move {
            let mut samples = vec![0i16; SAMPLES_PER_FRAME];
            for n in 0u64.. {
                tone(n, &mut samples);
                let frame = livekit::webrtc::audio_frame::AudioFrame {
                    data: samples.as_slice().into(),
                    sample_rate: SAMPLE_RATE,
                    num_channels: 1,
                    samples_per_channel: SAMPLES_PER_FRAME as u32,
                };
                if source.capture_frame(&frame).await.is_err() {
                    return;
                }
            }
        }
    });
    let publish = || async {
        let track = LocalAudioTrack::create_audio_track(
            "microphone",
            RtcAudioSource::Native(source.clone()),
        );
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            ..Default::default()
        };
        talker
            .local_participant()
            .publish_track(LocalTrack::Audio(track), options)
            .await
            .unwrap()
    };
    let t0 = Instant::now();
    let mut publication = publish().await;
    println!(
        "first heard {:?} after publishing",
        heard_after(&last_loud, t0).await
    );

    // Alternated, so that neither way gets a quieter moment of the machine.
    let (mut muted, mut unpublished) = (Vec::new(), Vec::new());
    for _ in 0..ROUNDS {
        publication.mute();
        tokio::time::sleep(QUIET).await;
        let t0 = Instant::now();
        publication.unmute();
        muted.push(heard_after(&last_loud, t0).await);

        talker
            .local_participant()
            .unpublish_track(&publication.sid())
            .await
            .unwrap();
        tokio::time::sleep(QUIET).await;
        let t0 = Instant::now();
        publication = publish().await;
        unpublished.push(heard_after(&last_loud, t0).await);
    }
    println!("unmute a muted track:      {}", summary(&mut muted));
    println!("publish a new one:         {}", summary(&mut unpublished));

    mouth.abort();
    ears.abort();
    talker.close().await.unwrap();
}

/// How long after `t0` the tone was heard.
async fn heard_after(last_loud: &Mutex<Option<Instant>>, t0: Instant) -> Duration {
    loop {
        if let Some(at) = *last_loud.lock().unwrap()
            && at > t0
        {
            return at - t0;
        }
        assert!(t0.elapsed() < T, "the tone never came back");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// Median and range, in ms.
fn summary(times: &mut [Duration]) -> String {
    times.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!(
        "median {:.0} ms, {:.0}–{:.0} ms over {} rounds",
        ms(times[times.len() / 2]),
        ms(times[0]),
        ms(times[times.len() - 1]),
        times.len()
    )
}
