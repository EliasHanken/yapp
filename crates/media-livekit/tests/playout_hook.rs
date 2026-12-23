//! The playout processing hook our webrtc-sys patch adds (third_party/README.md), over a
//! real connection inside this process: two peer connections on this machine, no media
//! server, and libwebrtc's stand-in for a sound card pulling the audio, so no device is
//! opened.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peers.rs"]
mod peers;
#[path = "support/tone.rs"]
mod tone;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::native::playout_processing::PlayoutProcessor;
use livekit::webrtc::prelude::*;
use peers::{T, received};
use tone::tone_share;
use yapp_media_livekit::{SAMPLE_RATE, SAMPLES_PER_FRAME};

/// Keeps what it is given, mixed to mono, then silences it.
struct Silence(Arc<Mutex<Vec<i16>>>);

impl PlayoutProcessor for Silence {
    fn process(&mut self, sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]) {
        assert_eq!(sample_rate_hz, SAMPLE_RATE as i32, "Opus's rate");
        assert_eq!(samples.len(), SAMPLES_PER_FRAME * num_channels, "10 ms");
        let mut seen = self.0.lock().unwrap();
        seen.extend(samples.iter().step_by(num_channels));
        samples.fill(0);
    }
}

/// Waits for a second of audio in `seen` that isn't silence.
async fn a_second_of(seen: &Mutex<Vec<i16>>) -> Vec<i16> {
    let enough = async {
        loop {
            {
                let seen = seen.lock().unwrap();
                if let Some(start) = seen.iter().position(|s| s.abs() > 1_000)
                    && seen.len() >= start + SAMPLE_RATE as usize
                {
                    return seen[start..].to_vec();
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(T, enough).await.expect("heard")
}

#[tokio::test(flavor = "multi_thread")]
async fn each_tracks_processor_gets_that_tracks_audio_until_cleared() {
    let (tracks, peers) = received(&PeerConnectionFactory::default(), &[440.0, 880.0, 660.0]).await;
    let seen: Vec<_> = (0..2).map(|_| Arc::new(Mutex::new(Vec::new()))).collect();
    // The third track has no processor: nobody else's gets its audio.
    for (track, seen) in tracks.iter().zip(&seen) {
        track.set_playout_processor(Box::new(Silence(seen.clone())));
    }
    let (first, second) = (a_second_of(&seen[0]).await, a_second_of(&seen[1]).await);
    for (heard, hz) in [(&first, 440.0), (&second, 880.0)] {
        let share = tone_share(heard, hz);
        assert!(share > 0.9, "{hz} Hz and nothing else: {share}");
    }

    // A stream of the track still gets the audio as it was received, not silenced.
    let mut stream = NativeAudioStream::new(tracks[0].clone(), SAMPLE_RATE as i32, 1);
    let streamed = async {
        let mut heard = Vec::new();
        while heard.len() < SAMPLE_RATE as usize {
            heard.extend_from_slice(&stream.next().await.unwrap().data);
        }
        heard
    };
    let streamed = tokio::time::timeout(T, streamed).await.unwrap();
    assert!(tone_share(&streamed, 440.0) > 0.9);

    // Cleared, it gets no more, while the other goes on.
    tracks[0].clear_playout_processor();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let len = |i: usize| seen[i].lock().unwrap().len();
    let (first, second) = (len(0), len(1));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(len(0), first, "cleared");
    assert!(len(1) > second, "the other goes on");
    for peer in peers {
        peer.close();
    }
}
