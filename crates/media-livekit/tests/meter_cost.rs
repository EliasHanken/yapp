//! What measuring your own voice costs (src/meter.rs): the CPU time of reading the
//! microphone track's stats every 100 ms during a call, against the same call without.
//!
//! A measurement, not a check: it prints the numbers. Two people in a room, one saying a
//! tone (no microphone), the other hearing it; the process's CPU time is taken over
//! stretches with and without the reads, alternated so neither gets a quieter moment of
//! the machine. CPU time comes from `ps`, so macOS only (Linux's `ps` counts whole
//! seconds). Build with `--release` for what ships: the SDK parses stats from JSON.
//!
//! Ignored by default (it takes about a minute). With a LiveKit running as in
//! tests/calls.rs:
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test --release -p yapp-media-livekit --test media_livekit meter_cost:: -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use livekit::prelude::*;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::stats::RtcStats;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::{Headless, SAMPLE_RATE, SAMPLES_PER_FRAME};
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend, Pass};

const ROUNDS: usize = 3;
const STRETCH: Duration = Duration::from_secs(10);
/// As src/meter.rs reads.
const EVERY: Duration = Duration::from_millis(100);

#[tokio::test]
#[ignore = "a measurement: run by hand against a LiveKit (see the header)"]
async fn what_reading_your_level_every_100_ms_costs() {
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

    // The listener plays what it hears into nothing, as a call would into speakers.
    let listener = pass(UserId::new());
    let (_listener, mut events) =
        Room::connect(&listener.url, &listener.token, RoomOptions::default())
            .await
            .unwrap();
    let ears = tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                ..
            } = event
            {
                let mut stream = NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
                tokio::spawn(async move { while stream.next().await.is_some() {} });
            }
        }
    });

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
                let frame = AudioFrame {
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
    let track = LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Native(source));
    let options = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..Default::default()
    };
    talker
        .local_participant()
        .publish_track(LocalTrack::Audio(track.clone()), options)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;

    let (mut without, mut with, mut reads) = (Duration::ZERO, Duration::ZERO, 0u32);
    for _ in 0..ROUNDS {
        let cpu = cpu_time();
        tokio::time::sleep(STRETCH).await;
        without += cpu_time() - cpu;

        let (cpu, until) = (cpu_time(), Instant::now() + STRETCH);
        let mut ticks = tokio::time::interval(EVERY);
        while Instant::now() < until {
            ticks.tick().await;
            let stats = track.get_stats().await.unwrap();
            assert!(stats.iter().any(|s| matches!(s, RtcStats::MediaSource(_))));
            reads += 1;
        }
        with += cpu_time() - cpu;
    }
    let wall = STRETCH * ROUNDS as u32;
    let share = |cpu: Duration| 100.0 * cpu.as_secs_f64() / wall.as_secs_f64();
    let extra = with.saturating_sub(without);
    println!(
        "a call: {:.2} % of a core; reading the level every {EVERY:?} as well: {:.2} %; \
         that is {:.2} % more, {:.0} µs a read ({reads} reads)",
        share(without),
        share(with),
        share(with) - share(without),
        extra.as_secs_f64() * 1e6 / f64::from(reads),
    );

    mouth.abort();
    ears.abort();
    talker.close().await.unwrap();
}

/// This process's CPU time so far, user and system, to 10 ms.
fn cpu_time() -> Duration {
    let out = std::process::Command::new("ps")
        .args(["-o", "cputime=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    // [[hh:]mm:]ss.cc
    let secs = text.trim().split(':').fold(0.0, |total, part| {
        total * 60.0 + part.parse::<f64>().unwrap()
    });
    Duration::from_secs_f64(secs)
}
