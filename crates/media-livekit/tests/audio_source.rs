//! The SDK's queued audio source, which calls without devices send from, is let go while
//! its queue still plays. No device is opened, and no LiveKit is needed.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::mpsc;
use std::time::Duration;

use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;

const RATE: u32 = 48_000;
/// Every 10 ms the source moves all it still holds to the front of its buffer. This much
/// (about the most it takes) makes that long enough to be caught in the middle of it.
const QUEUE_MS: u32 = 80_000;
const ROUNDS: u64 = 300;

/// The source freed its buffer first and stopped the thread that moves it after, so that
/// thread could go on in memory given back (third_party/README.md): the process crashed,
/// here or wherever that memory was used next, or the thread never came to an end.
#[tokio::test]
async fn a_source_let_go_while_it_plays_stops_before_its_buffer_is_freed() {
    let sound = vec![1_000; (RATE / 1_000 * QUEUE_MS) as usize];
    for round in 0..ROUNDS {
        let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, 1, QUEUE_MS);
        let frame = AudioFrame {
            data: sound.as_slice().into(),
            sample_rate: RATE,
            num_channels: 1,
            samples_per_channel: sound.len() as u32,
        };
        source.capture_frame(&frame).await.unwrap();
        // At another moment of its 10 ms each time.
        std::thread::sleep(Duration::from_micros(round * 1_370 % 10_000));
        // On a thread of its own, so that one that never ends fails the test.
        let (gone, went) = mpsc::channel();
        std::thread::spawn(move || {
            drop(source);
            let _ = gone.send(());
        });
        went.recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("round {round}: the source's thread never stopped"));
    }
}
