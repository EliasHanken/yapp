//! Two peer connections inside this process, with no media server and no device: what is
//! received plays into libwebrtc's stand-in for a sound card.

use std::time::Duration;

use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use livekit::webrtc::prelude::*;
use tokio::sync::mpsc;
use yapp_media_livekit::{Headless, SAMPLE_RATE, SAMPLES_PER_FRAME};

/// How long anything may take on a busy machine.
pub const T: Duration = Duration::from_secs(20);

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

/// Connects two of `factory`'s peers, the first sending a tone for each of `tones`; gives back the
/// tracks as the second receives them, in order, and the peers to keep them going.
pub async fn received(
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
