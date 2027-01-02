//! The playout processing hook our webrtc-sys patch adds (third_party/README.md), over a
//! real connection inside this process: two peer connections on this machine, no media
//! server, and libwebrtc's stand-in for a sound card pulling the audio, so no device is
//! opened.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peers.rs"]
mod peers;
#[path = "support/tone.rs"]
mod tone;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::native::playout_processing::{OnlyProcessed, PlayoutProcessor, frames_mixed};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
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

/// Of what comes from now on.
async fn another_second_of(seen: &Mutex<Vec<i16>>) -> Vec<i16> {
    seen.lock().unwrap().clear();
    a_second_of(seen).await
}

/// One test at a time: what [`OnlyProcessed`] does goes for the whole process.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread")]
async fn each_tracks_processor_gets_that_tracks_audio_until_cleared() {
    let _turn = TURN.lock().await;
    let factory = PeerConnectionFactory::default();
    let (tracks, peers) = received(&factory, &[440.0, 880.0, 660.0]).await;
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

/// Makes two channels of one, and keeps what it's given on the way.
struct Spreads {
    given: Arc<Mutex<Vec<i16>>>,
    just_now: Vec<i16>,
}

impl PlayoutProcessor for Spreads {
    fn process(&mut self, _: i32, num_channels: usize, samples: &mut [i16]) {
        assert_eq!(num_channels, 1, "a new frame, whatever became of the last");
        self.just_now = samples.to_vec();
    }

    fn spread(&mut self, sample_rate_hz: i32, samples: &mut [i16]) -> bool {
        assert_eq!(sample_rate_hz, SAMPLE_RATE as i32);
        assert_eq!(samples.len(), 2 * SAMPLES_PER_FRAME, "room for both");
        let one = &samples[..SAMPLES_PER_FRAME];
        assert_eq!(one, self.just_now, "as processing left it");
        self.given.lock().unwrap().extend_from_slice(one);
        samples.fill(0);
        true
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_processor_may_make_two_channels_of_every_frame() {
    let _turn = TURN.lock().await;
    let factory = PeerConnectionFactory::default();
    let (tracks, peers) = received(&factory, &[440.0]).await;
    let given = Arc::new(Mutex::new(Vec::new()));
    tracks[0].set_playout_processor(Box::new(Spreads {
        given: given.clone(),
        just_now: Vec::new(),
    }));
    for _ in 0..2 {
        let share = tone_share(&another_second_of(&given).await, 440.0);
        assert!(share > 0.9, "the voice, frame after frame: {share}");
    }
    for peer in peers {
        peer.close();
    }
}

/// So nothing is played as it comes before the app has heard of a track.
#[tokio::test(flavor = "multi_thread")]
async fn a_track_without_a_processor_is_silent_while_that_is_held() {
    let _turn = TURN.lock().await;
    let factory = PeerConnectionFactory::default();
    let (tracks, peers) = received(&factory, &[440.0, 880.0]).await;
    let seen: Vec<Arc<Mutex<Vec<i16>>>> = tracks.iter().map(|_| Arc::default()).collect();
    let over = |n: usize| {
        let processor = Silence(Arc::clone(&seen[n]));
        tracks[n].set_playout_processor(Box::new(processor));
    };
    over(0);
    another_second_of(&seen[0]).await;
    assert_eq!(OnlyProcessed::silenced(), 0, "not held");

    let held = [OnlyProcessed::new(), OnlyProcessed::new()];
    let share = tone_share(&another_second_of(&seen[0]).await, 440.0);
    assert!(share > 0.9, "its processor still gets it: {share}");
    let silenced = OnlyProcessed::silenced();
    assert!(silenced > 50, "the other is silent: {silenced} frames");
    let [one, other] = held;
    drop(one);
    another_second_of(&seen[0]).await;
    assert!(OnlyProcessed::silenced() > silenced + 50, "still held");

    over(1);
    another_second_of(&seen[1]).await;
    let silenced = OnlyProcessed::silenced();
    another_second_of(&seen[1]).await;
    assert_eq!(OnlyProcessed::silenced(), silenced, "it has one now");

    tracks[1].clear_playout_processor();
    drop(other);
    // A frame may be in the making.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let silenced = OnlyProcessed::silenced();
    another_second_of(&seen[0]).await;
    assert_eq!(OnlyProcessed::silenced(), silenced, "not held any more");
    for peer in peers {
        peer.close();
    }
}

/// What a call does when its speakers changed format (src/playout.rs), here on the stand-in
/// for a sound card: someone's volume, and that you muted them, mustn't come off with it,
/// and nothing of them is played without.
#[tokio::test(flavor = "multi_thread")]
async fn a_tracks_processor_stays_on_it_when_playout_starts_again() {
    let _turn = TURN.lock().await;
    let factory = PeerConnectionFactory::default();
    let (tracks, peers) = received(&factory, &[440.0]).await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    tracks[0].set_playout_processor(Box::new(Silence(seen.clone())));
    a_second_of(&seen).await;
    let _held = OnlyProcessed::new();
    let silenced = OnlyProcessed::silenced();

    assert!(factory.stop_playout());
    // A mix under way may still end.
    tokio::time::sleep(Duration::from_millis(100)).await;
    seen.lock().unwrap().clear();
    let mixed = frames_mixed();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(seen.lock().unwrap().is_empty(), "nothing is played");
    assert_eq!(frames_mixed(), mixed, "which the count says too");
    assert!(factory.init_playout() && factory.start_playout());
    let share = tone_share(&a_second_of(&seen).await, 440.0);
    assert!(frames_mixed() >= mixed + 100, "a second of it");
    assert!(
        share > 0.9,
        "the same voice, through the same processor: {share}"
    );
    assert_eq!(OnlyProcessed::silenced(), silenced, "each frame through it");
    for peer in peers {
        peer.close();
    }
}

/// Letting go of the last hold on a track waits for libwebrtc's signaling thread. That one
/// looks up tracks itself as they arrive, so nobody may let go of one while it can't: a call
/// would stand still for good.
#[test]
fn letting_go_of_tracks_while_others_are_looked_up_stops_nothing() {
    /// It takes a coincidence: about every other round has it.
    const ROUNDS: usize = 30;
    // What it plays has no processor, and the other tests count that.
    let _turn = TURN.blocking_lock();
    let (done, is_done) = mpsc::channel();
    let rounds = move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _in_it = runtime.enter();
        for _ in 0..ROUNDS {
            // New each time: the more tracks there ever were, the less it's this one's turn.
            let factory = PeerConnectionFactory::default();
            let (_, peers) = runtime.block_on(received(&factory, &[440.0]));
            lets_go_while_looked_up(&factory, &peers[1].receivers()[0]);
            peers.iter().for_each(PeerConnection::close);
            done.send(()).unwrap();
        }
    };
    // On a thread of its own: one that's stuck can't be stopped.
    std::thread::spawn(rounds);
    for round in 0..ROUNDS {
        let goes_on = is_done.recv_timeout(T);
        goes_on.unwrap_or_else(|_| panic!("everything stands still in round {round}"));
    }
}

fn lets_go_while_looked_up(factory: &PeerConnectionFactory, receiver: &RtpReceiver) {
    let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 0);
    let brief: Vec<_> = (0..32)
        .map(|_| factory.create_audio_track("brief", source.clone()))
        .collect();
    let peer = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    let (busy, is_busy) = mpsc::channel();
    let looked_up = receiver.clone();
    // On the signaling thread.
    peer.on_negotiation_needed(Some(Box::new(move |_| {
        busy.send(()).ok();
        std::thread::sleep(Duration::from_millis(20));
        looked_up.track();
    })));
    let over = &AtomicBool::new(false);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                receiver.track();
            }
        });
        threads.spawn(move || {
            is_busy.recv().unwrap();
            std::thread::scope(|threads| {
                for track in brief {
                    threads.spawn(move || drop(track));
                }
            });
            over.store(true, Ordering::Relaxed);
        });
        let sent = factory.create_audio_track("sent", source.clone());
        peer.add_track(sent.into(), &["sent"]).unwrap();
    });
    peer.close();
}

/// How a device that couldn't be opened is told from one that isn't in use: this factory has
/// no microphone.
#[test]
fn what_was_asked_for_is_known_until_its_stopped_though_it_doesnt_run() {
    let factory = PeerConnectionFactory::default();
    let asked = || (factory.adm_playout_asked(), factory.adm_recording_asked());
    assert_eq!(asked(), (false, false));
    factory.init_recording();
    assert!(!factory.recording_is_initialized());
    assert_eq!(asked(), (false, true));
    factory.init_playout();
    assert_eq!(asked(), (true, true));
    factory.stop_recording();
    factory.stop_playout();
    assert_eq!(asked(), (false, false));
}
