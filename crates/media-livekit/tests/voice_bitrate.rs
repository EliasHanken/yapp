//! What Opus's bitrate ceiling does to a voice: speech (tests/fixtures/keyboard-clean.wav,
//! its spoken part, round and round) published at several ceilings through a real
//! LiveKit: what the encoder aims for, what goes out, and whether a listener still
//! hears the band above 8 kHz. For the choice of `VOICE_BITRATE` in src/call.rs
//! (docs/research/noise-suppression.md, "Crispness").
//!
//! A measurement, not a check: it prints the numbers. No microphone and no audio
//! processing: the talker sends through `NativeAudioSource`, so this is Opus and the
//! network alone. Each ceiling gets rooms of its own, so the encoder starts afresh.
//!
//! Ignored by default (about a minute). With a LiveKit running as in tests/calls.rs, and
//! no YAPP server using it meanwhile: a server's reconciling takes out participants it
//! didn't admit, as these are.
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test -p yapp-media-livekit --test media_livekit voice_bitrate:: -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::options::{AudioEncoding, audio};
use livekit::prelude::*;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::stats::RtcStats;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::{SAMPLE_RATE, SAMPLES_PER_FRAME};
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend, Pass};

/// How long each ceiling is sent before listening, and how long it is listened to.
const SETTLE: Duration = Duration::from_secs(3);
const LISTEN: Duration = Duration::from_secs(4);
/// Half-second stretches compared, each aligned on its own (the jitter buffer may
/// stretch time a little).
const STRETCH: usize = SAMPLE_RATE as usize / 2;

/// The fixture's speech, without the silence before and after it.
fn speech() -> Vec<i16> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/keyboard-clean.wav");
    let all: Vec<i16> = hound::WavReader::open(path)
        .unwrap()
        .samples::<i16>()
        .map(Result::unwrap)
        .collect();
    let first = all.iter().position(|s| s.unsigned_abs() > 300).unwrap();
    let last = all.iter().rposition(|s| s.unsigned_abs() > 300).unwrap();
    all[first..=last].to_vec()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: run by hand against a LiveKit (see the header)"]
async fn what_the_bitrate_ceiling_does_to_a_voice() {
    let var = |name: &str| std::env::var(name).expect(name);
    let url = var("YAPP_TEST_LIVEKIT_URL");
    let media = LiveKit::new(LiveKitConfig {
        public_url: url.clone(),
        api_url: url.replacen("ws", "http", 1),
        api_key: var("YAPP_TEST_LIVEKIT_KEY"),
        api_secret: ApiSecret::new(var("YAPP_TEST_LIVEKIT_SECRET")),
    })
    .unwrap();
    let speech = Arc::new(speech());
    println!(
        "| ceiling | sent, kbit/s (RTP payload) | encoder target, kbit/s | codec | above 8 kHz, heard against said |"
    );
    for ceiling in [
        None,
        Some(audio::SPEECH.encoding.max_bitrate),
        Some(32_000),
        Some(audio::MUSIC.encoding.max_bitrate),
        Some(64_000),
        Some(96_000),
    ] {
        let row = measure(&media, &speech, ceiling).await;
        let name = ceiling.map_or("SDK default".into(), |b| format!("{} kbit/s", b / 1000));
        println!(
            "| {name} | {:.1} | {} | {} | {:+.1} dB |",
            row.sent_kbps,
            row.target_kbps
                .map_or("not reported".into(), |t| format!("{t:.1}")),
            row.codec,
            row.high_band
        );
    }
}

struct Row {
    sent_kbps: f64,
    target_kbps: Option<f64>,
    codec: String,
    high_band: f64,
}

async fn measure(media: &LiveKit, speech: &Arc<Vec<i16>>, ceiling: Option<u64>) -> Row {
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

    let heard: Arc<Mutex<Option<Vec<i16>>>> = Arc::default();
    let listener = pass(UserId::new());
    let (listener_room, mut events) =
        Room::connect(&listener.url, &listener.token, RoomOptions::default())
            .await
            .unwrap();
    let ears = tokio::spawn({
        let heard = heard.clone();
        async move {
            while let Some(event) = events.recv().await {
                if let RoomEvent::TrackSubscribed {
                    track: RemoteTrack::Audio(track),
                    ..
                } = event
                {
                    let heard = heard.clone();
                    let mut stream =
                        NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
                    tokio::spawn(async move {
                        while let Some(frame) = stream.next().await {
                            if let Some(h) = heard.lock().unwrap().as_mut() {
                                h.extend_from_slice(&frame.data);
                            }
                        }
                    });
                }
            }
        }
    });

    let talker = pass(UserId::new());
    let (talker_room, _talker_events) =
        Room::connect(&talker.url, &talker.token, RoomOptions::default())
            .await
            .unwrap();
    let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let mouth = tokio::spawn({
        let (source, speech) = (source.clone(), speech.clone());
        async move {
            let mut samples = vec![0i16; SAMPLES_PER_FRAME];
            for n in 0usize.. {
                for (i, s) in samples.iter_mut().enumerate() {
                    *s = speech[(n * SAMPLES_PER_FRAME + i) % speech.len()];
                }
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
    let track = LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Native(source));
    talker_room
        .local_participant()
        .publish_track(
            LocalTrack::Audio(track),
            TrackPublishOptions {
                source: TrackSource::Microphone,
                audio_encoding: ceiling.map(|max_bitrate| AudioEncoding { max_bitrate }),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    tokio::time::sleep(SETTLE).await;
    let before = sent(&talker_room).await;
    *heard.lock().unwrap() = Some(vec![]);
    tokio::time::sleep(LISTEN).await;
    let after = sent(&talker_room).await;
    let heard = heard.lock().unwrap().take().unwrap();

    mouth.abort();
    ears.abort();
    let _ = talker_room.close().await;
    let _ = listener_room.close().await;

    let high_band = high_band_kept(&heard, speech);
    Row {
        sent_kbps: after.bytes.saturating_sub(before.bytes) as f64 * 8.0
            / LISTEN.as_secs_f64()
            / 1000.0,
        target_kbps: after.target.map(|t| t / 1000.0),
        codec: after.codec,
        high_band,
    }
}

struct Sent {
    bytes: u64,
    target: Option<f64>,
    codec: String,
}

async fn sent(room: &Room) -> Sent {
    let stats = room.get_stats().await.unwrap();
    let mut sent = Sent {
        bytes: 0,
        target: None,
        codec: String::new(),
    };
    let mut codec_id = String::new();
    for s in &stats.publisher_stats {
        if let RtcStats::OutboundRtp(out) = s
            && out.stream.kind == "audio"
        {
            sent.bytes += out.sent.bytes_sent;
            sent.target =
                (out.outbound.target_bitrate > 0.0).then_some(out.outbound.target_bitrate);
            codec_id = out.stream.codec_id.clone();
        }
    }
    for s in &stats.publisher_stats {
        if let RtcStats::Codec(c) = s
            && c.rtc.id == codec_id
        {
            sent.codec = format!("{} {}", c.codec.mime_type, c.codec.sdp_fmtp_line);
        }
    }
    sent
}

/// How much quieter (or louder) what was heard is above 8 kHz than what was said, in
/// dB, over stretches each aligned on its own.
///
/// Not SI-SDR: tried, it came out at 7.5 dB for every ceiling from 24 to 96 kbit/s (and
/// as low below 4 kHz), so it measures the jitter buffer's timing and this alignment,
/// not Opus.
fn high_band_kept(heard: &[i16], said: &[i16]) -> f64 {
    let heard: Vec<f64> = heard.iter().map(|s| f64::from(*s)).collect();
    let said: Vec<f64> = said.iter().map(|s| f64::from(*s)).collect();
    let (mut high_heard, mut high_said) = (0.0, 0.0);
    for start in (0..heard.len().saturating_sub(STRETCH)).step_by(STRETCH) {
        let piece = &heard[start..start + STRETCH];
        if energy(piece) < 1e3 * STRETCH as f64 {
            continue; // the loop's join, or not heard yet
        }
        let at = best_match(piece, &said);
        let reference: Vec<f64> = (0..STRETCH).map(|i| said[(at + i) % said.len()]).collect();
        high_heard += energy(&high_pass(piece));
        high_said += energy(&high_pass(&reference));
    }
    10.0 * (high_heard / high_said).log10()
}

/// Where in `said` (round and round) `piece` starts: coarse on every 8th sample, then
/// to the sample.
fn best_match(piece: &[f64], said: &[f64]) -> usize {
    let score = |at: usize, step: usize| -> f64 {
        (0..piece.len())
            .step_by(step)
            .map(|i| piece[i] * said[(at + i) % said.len()])
            .sum()
    };
    let coarse = (0..said.len())
        .step_by(8)
        .max_by(|a, b| score(*a, 8).total_cmp(&score(*b, 8)))
        .unwrap();
    (coarse + said.len() - 8..coarse + said.len() + 8)
        .map(|at| at % said.len())
        .max_by(|a, b| score(*a, 1).total_cmp(&score(*b, 1)))
        .unwrap()
}

fn energy(x: &[f64]) -> f64 {
    x.iter().map(|s| s * s).sum()
}

/// Above 8 kHz: two second-order high-pass sections (RBJ's cookbook, Q 0.707) at 48 kHz.
fn high_pass(x: &[f64]) -> Vec<f64> {
    let w = 2.0 * std::f64::consts::PI * 8_000.0 / f64::from(SAMPLE_RATE);
    let (cos, alpha) = (w.cos(), w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2));
    let a0 = 1.0 + alpha;
    let b = [
        (1.0 + cos) / 2.0 / a0,
        -(1.0 + cos) / a0,
        (1.0 + cos) / 2.0 / a0,
    ];
    let a = [-2.0 * cos / a0, (1.0 - alpha) / a0];
    let mut y = x.to_vec();
    for _ in 0..2 {
        let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
        for s in &mut y {
            let x0 = *s;
            let out = b[0] * x0 + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
            (x2, x1, y2, y1) = (x1, x0, y1, out);
            *s = out;
        }
    }
    y
}
