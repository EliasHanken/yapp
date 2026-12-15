//! Mouth-to-ear delay through LiveKit, measured once (M2a slice 6): a talker sends a
//! short tone burst every second, out of silence, noting when each burst's first frame
//! goes in; a listener notes when each burst first comes out loud. The delay is the
//! difference (one process, one clock).
//!
//! What it includes: libwebrtc taking the frame in, Opus encoding and packetising (20 ms
//! packets), the network to LiveKit and back out (here loopback, plus Docker's port
//! forwarding), LiveKit forwarding it, the listener's jitter buffer and decoding, and
//! playout pulling it out in 10 ms frames. What it leaves out: real devices. There is no
//! microphone buffer, no speaker buffer, and no echo cancellation or noise suppression
//! on the way in, which together typically add tens of milliseconds more. Frames are
//! 10 ms, so each reading is only as fine as that.
//!
//! The talker hands frames straight to libwebrtc (no queue), every 10 ms, as a
//! microphone would. The bots in the other tests queue 100 ms ahead instead, which would
//! count here as delay.
//!
//! A measurement: it prints the numbers and asserts only that every burst arrives.
//! Ignored by default (about 25 s). With a LiveKit running as in tests/calls.rs:
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test -p yapp-media-livekit --test mouth_to_ear -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use livekit::prelude::*;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use support::{LOUD, livekit};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::{Headless, SAMPLE_RATE, SAMPLES_PER_FRAME};
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend, Pass};

/// Bursts measured, after [`WARM_UP`] that aren't (the jitter buffer settling).
const BURSTS: usize = 20;
const WARM_UP: usize = 3;
/// Frames (10 ms) between burst starts, and in each burst.
const EVERY: u64 = 100;
const BURST: u64 = 10;

#[tokio::test]
#[ignore = "a measurement: run by hand against a LiveKit (see the header)"]
async fn mouth_to_ear_delay_through_livekit_on_loopback() {
    let lk = livekit().expect("a LiveKit (see the header)");
    let media = LiveKit::new(LiveKitConfig {
        public_url: lk.url.clone(),
        api_url: lk.api_url.clone(),
        api_key: lk.key.clone(),
        api_secret: ApiSecret::new(lk.secret.clone()),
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

    // The listener sends the moment each burst starts being heard.
    let (heard_tx, mut heard) = mpsc::unbounded_channel::<Instant>();
    let listener = pass(UserId::new());
    let (_listener, mut events) =
        Room::connect(&listener.url, &listener.token, RoomOptions::default())
            .await
            .unwrap();
    let ear = tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                ..
            } = event
            {
                let heard_tx = heard_tx.clone();
                let mut stream = NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
                tokio::spawn(async move {
                    let mut loud = false;
                    while let Some(frame) = stream.next().await {
                        let now_loud = frame.data.iter().any(|s| s.unsigned_abs() > LOUD);
                        if now_loud && !loud {
                            let _ = heard_tx.send(Instant::now());
                        }
                        loud = now_loud;
                    }
                });
            }
        }
    });

    // The talker: silence, and a 100 ms burst of 1 kHz every second.
    let talker = pass(UserId::new());
    let (talker, _talker_events) =
        Room::connect(&talker.url, &talker.token, RoomOptions::default())
            .await
            .unwrap();
    let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 0);
    let track =
        LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Native(source.clone()));
    let options = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..Default::default()
    };
    talker
        .local_participant()
        .publish_track(LocalTrack::Audio(track), options)
        .await
        .unwrap();

    let tone = Headless::tone(1_000.0);
    let mut samples = vec![0i16; SAMPLES_PER_FRAME];
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    let mut said = Vec::new();
    for n in 0..(WARM_UP + BURSTS) as u64 * EVERY {
        tick.tick().await;
        if n % EVERY < BURST {
            tone(n, &mut samples);
        } else {
            samples.fill(0);
        }
        if n % EVERY == 0 {
            said.push(Instant::now());
        }
        let frame = AudioFrame {
            data: samples.as_slice().into(),
            sample_rate: SAMPLE_RATE,
            num_channels: 1,
            samples_per_channel: SAMPLES_PER_FRAME as u32,
        };
        source.capture_frame(&frame).await.unwrap();
    }
    tokio::time::sleep(Duration::from_secs(1)).await;

    // Each burst against the first onset heard after it went in, within the second.
    let mut onsets = Vec::new();
    while let Ok(at) = heard.try_recv() {
        onsets.push(at);
    }
    let mut delays: Vec<Duration> = said
        .iter()
        .skip(WARM_UP)
        .filter_map(|&sent| {
            onsets
                .iter()
                .find(|&&at| at > sent && at - sent < Duration::from_secs(1))
                .map(|&at| at - sent)
        })
        .collect();
    assert_eq!(delays.len(), BURSTS, "every burst is heard");
    delays.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "mouth to ear over {BURSTS} bursts: median {:.0} ms, {:.0}–{:.0} ms, 90th percentile {:.0} ms",
        ms(delays[BURSTS / 2]),
        ms(delays[0]),
        ms(delays[BURSTS - 1]),
        ms(delays[BURSTS * 9 / 10]),
    );
    println!(
        "each (ms): {:?}",
        delays.iter().map(|&d| ms(d).round()).collect::<Vec<_>>()
    );

    ear.abort();
    talker.close().await.unwrap();
}
