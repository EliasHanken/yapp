//! The sound of your own share, sent as a track of its own beside the picture. No real
//! screen or window has any yet ([`OpenSource::sound`](crate::capture::OpenSource::sound)):
//! only drawn ones do, so that hearing a share can be tried.

use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use tokio::task::JoinHandle;

use crate::headless::{self, Pace, SAMPLE_RATE, Say};
use crate::noise::CaptureNoise;
use crate::sent::Sent;

/// The sound of a share that is up; dropping it silences it.
pub(super) struct OwnSound(JoinHandle<()>);

impl Drop for OwnSound {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Send `say` into `room` as the sound of your share. `None` if the room doesn't take it
/// (you may not speak there): the picture goes on without.
pub(super) async fn publish(room: &Room, sent: &Sent, say: Say) -> Option<OwnSound> {
    let pace = Pace::default();
    let options = AudioSourceOptions::default();
    let source = NativeAudioSource::new(options, SAMPLE_RATE, 1, pace.queue_ms());
    let track =
        LocalAudioTrack::create_audio_track("screen_audio", RtcAudioSource::Native(source.clone()));
    let published = sent.publish(room, LocalTrack::Audio(track), publish_options());
    if let Err(e) = published.await {
        tracing::warn!("sharing without sound: {e}");
        return None;
    }
    // Noise suppression is for voices.
    let (unchanged, _) = CaptureNoise::new(false);
    Some(OwnSound(headless::speak(source, say, pace, unchanged)))
}

/// Sent all the time: what's quiet in a film or a game isn't a pause in speaking.
fn publish_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        dtx: false,
        ..Default::default()
    }
}
