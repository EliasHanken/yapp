//! The playout processing hook our webrtc-sys patch adds (third_party/README.md), over a
//! real connection inside this process: two peer connections on this machine, no media
//! server, and libwebrtc's stand-in for a sound card pulling the audio, so no device is
//! opened.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/tone.rs"]
mod tone;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::native::playout_processing::{OnlyProcessed, PlayoutProcessor};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use livekit::webrtc::prelude::*;
use tokio::sync::mpsc;
use tone::tone_share;
use yapp_media_livekit::{Headless, SAMPLE_RATE, SAMPLES_PER_FRAME};

/// How long anything may take on a busy machine.
const T: Duration = Duration::from_secs(20);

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

/// Sends `hz` into `source` for as long as the test runs.
fn say(source: NativeAudioSource, hz: f64) {
    tokio::spawn(async move {
        let tone = Headless::tone(hz);
        let mut samples = vec![0; SAMPLES_PER_FRAME];
        for n in 0.. {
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
    });
}

/// Passes `from`'s candidates on to `to`.
fn trickle(mut from: mpsc::UnboundedReceiver<IceCandidate>, to: PeerConnection) {
    tokio::spawn(async move {
        while let Some(candidate) = from.recv().await {
            let _ = to.add_ice_candidate(candidate).await;
        }
    });
}

/// Connects two peers, the first sending a tone for each of `tones`; gives back the
/// tracks as the second receives them, in order, and the peers to keep them going.
async fn received(
    factory: &PeerConnectionFactory,
    tones: &[f64],
) -> (Vec<RtcAudioTrack>, [PeerConnection; 2]) {
    let peer = || {
        let peer = factory
            .create_peer_connection(RtcConfiguration::default())
            .unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        peer.on_ice_candidate(Some(Box::new(move |c| drop(tx.send(c)))));
        (peer, rx)
    };
    let ((talker, talker_ice), (listener, listener_ice)) = (peer(), peer());
    let (tx, mut tracks) = mpsc::unbounded_channel();
    listener.on_track(Some(Box::new(move |event| {
        if let MediaStreamTrack::Audio(track) = event.track {
            let _ = tx.send(track);
        }
    })));
    for hz in tones {
        let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
        let track = factory.create_audio_track(&format!("tone-{hz}"), source.clone());
        talker.add_track(track.into(), &["tones"]).unwrap();
        say(source, *hz);
    }
    let offer = talker.create_offer(OfferOptions::default()).await.unwrap();
    talker.set_local_description(offer.clone()).await.unwrap();
    listener.set_remote_description(offer).await.unwrap();
    let answer = listener
        .create_answer(AnswerOptions::default())
        .await
        .unwrap();
    listener
        .set_local_description(answer.clone())
        .await
        .unwrap();
    talker.set_remote_description(answer).await.unwrap();
    trickle(talker_ice, listener.clone());
    trickle(listener_ice, talker.clone());
    let mut got = Vec::new();
    for _ in tones {
        got.push(
            tokio::time::timeout(T, tracks.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    (got, [talker, listener])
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
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(seen.lock().unwrap().is_empty(), "nothing is played");
    assert!(factory.init_playout() && factory.start_playout());
    let share = tone_share(&a_second_of(&seen).await, 440.0);
    assert!(
        share > 0.9,
        "the same voice, through the same processor: {share}"
    );
    assert_eq!(OnlyProcessed::silenced(), silenced, "each frame through it");
    for peer in peers {
        peer.close();
    }
}
