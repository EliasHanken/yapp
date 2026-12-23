//! The sound of your own share, sent as a track of its own beside the picture. No real
//! screen or window has any yet ([`OpenSource::sound`](crate::capture::OpenSource::sound)):
//! only drawn ones do, so that hearing a share can be tried.

use std::sync::Arc;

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

impl OwnSound {
    /// Send `say` into `room` as the sound of your share, once the room has taken it. The
    /// share doesn't wait for that, so that it can be stopped meanwhile. If the room doesn't
    /// take it (you may not speak there), the picture goes on without.
    pub(super) fn start(room: Arc<Room>, sent: Sent, say: Say) -> OwnSound {
        let pace = Pace::default();
        let options = AudioSourceOptions::default();
        let source = NativeAudioSource::new(options, SAMPLE_RATE, 1, pace.queue_ms());
        let track = LocalTrack::Audio(LocalAudioTrack::create_audio_track(
            "screen_audio",
            RtcAudioSource::Native(source.clone()),
        ));
        // Now, not in the task: the share may be stopped before that begins.
        sent.expect(&track);
        // Not ended with the share: only when it's done is it known what to take out.
        tokio::spawn(async move {
            let published = sent.publish_expected(&room, track, publish_options());
            if let Err(e) = published.await {
                tracing::warn!("sharing without sound: {e}");
            }
        });
        // Noise suppression is for voices.
        let (unchanged, _) = CaptureNoise::new(false);
        OwnSound(headless::speak(source, say, pace, unchanged))
    }
}

/// Sent all the time: what's quiet in a film or a game isn't a pause in speaking.
fn publish_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        dtx: false,
        ..Default::default()
    }
}
