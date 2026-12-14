//! Built twice, without and with the `livekit` feature, to measure what the SDK and
//! libwebrtc add to a release binary. With it, the program does what the desktop app's
//! voice client would: join a room and publish a microphone track.

#[tokio::main]
async fn main() {
    let url = std::env::args().nth(1).unwrap_or_default();
    let token = std::env::args().nth(2).unwrap_or_default();
    #[cfg(feature = "livekit")]
    join(&url, &token).await;
    #[cfg(not(feature = "livekit"))]
    println!("{} {}", url.len(), token.len());
}

#[cfg(feature = "livekit")]
async fn join(url: &str, token: &str) {
    use livekit::prelude::*;
    use livekit::webrtc::audio_source::native::NativeAudioSource;
    use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};

    let Ok((room, _events)) = Room::connect(url, token, RoomOptions::default()).await else {
        return;
    };
    let source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 100);
    let track = LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(source));
    let options = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..Default::default()
    };
    let _ = room
        .local_participant()
        .publish_track(LocalTrack::Audio(track), options)
        .await;
    // The device module and its echo cancellation, noise suppression and gain control.
    let _ = PlatformAudio::new();
}
