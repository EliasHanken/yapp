//! The sound of your own share, sent as a track of its own beside the picture. No real
//! screen or window has any yet ([`OpenSource::sound`](crate::capture::OpenSource::sound)):
//! only drawn ones do, so that hearing a share can be tried.
//!
//! It goes out only while you may speak in the room. A mute for everyone takes it out, by the
//! server's doing, and the SDK (0.13) still counts it as published; so it's taken out here
//! too, and a new track of the same sound goes in once you may again, as the microphone's
//! does ([`crate::call`]). The picture goes on meanwhile.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use tokio::task::JoinHandle;

use crate::headless::{self, Pace, SAMPLE_RATE, Say};
use crate::noise::CaptureNoise;
use crate::rights::allowed;
use crate::sent::Sent;

/// The sound of your share in one call. Cheap to clone.
#[derive(Clone)]
pub(crate) struct OwnSound {
    sent: Sent,
    /// Held while deciding what goes into the room, so that a sound which has ended never
    /// goes in after it was taken out.
    now: Arc<Mutex<Option<Playing>>>,
}

/// The sound that goes with the share there is now; dropping it silences it.
struct Playing {
    source: NativeAudioSource,
    speaking: JoinHandle<()>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.speaking.abort();
    }
}

impl Default for OwnSound {
    fn default() -> Self {
        OwnSound {
            sent: Sent::new(TrackSource::ScreenshareAudio),
            now: Arc::default(),
        }
    }
}

impl OwnSound {
    pub(crate) fn sent(&self) -> &Sent {
        &self.sent
    }

    /// Send `say` into `room` as the sound of your share, once the room has taken it. The
    /// share doesn't wait for that, so that it can be stopped meanwhile. While the room
    /// doesn't take it (you may not speak there), the picture goes on without.
    pub(super) fn start(&self, room: &Arc<Room>, say: Say) {
        let pace = Pace::default();
        let options = AudioSourceOptions::default();
        let source = NativeAudioSource::new(options, SAMPLE_RATE, 1, pace.queue_ms());
        // Noise suppression is for voices.
        let (unchanged, _) = CaptureNoise::new(false);
        let speaking = headless::speak(source.clone(), say, pace, unchanged);
        *self.lock() = Some(Playing { source, speaking });
        if allowed(&room.local_participant(), self.sent.source()) {
            self.put_in(room);
        }
    }

    /// The share is over: take its sound out of `room`.
    pub(super) async fn stop(&self, room: &Room) {
        self.fall_silent();
        self.sent.unpublish(room).await;
    }

    /// As [`stop`](Self::stop), without telling the room.
    pub(super) fn fall_silent(&self) {
        self.lock().take();
    }

    /// What you may send into `room` changed: whether you `may` send this, as it was said
    /// then. By now that may have changed again, but then this is called again.
    pub(crate) async fn rights_changed(&self, room: &Arc<Room>, may: bool) {
        match may {
            true => self.put_in(room),
            false => self.sent.unpublish(room).await,
        }
    }

    /// A reconnect is over: put it back if it was left out of `room`.
    pub(crate) async fn reconnected(&self, room: &Arc<Room>) {
        let may = allowed(&room.local_participant(), self.sent.source());
        if !may || self.sent.is_lost(room) {
            self.sent.unpublish(room).await;
        }
        if may {
            self.put_in(room);
        }
    }

    /// Put the sound of the share into `room`, if there is any and it isn't in it or on its
    /// way.
    fn put_in(&self, room: &Arc<Room>) {
        let track = {
            let now = self.lock();
            let Some(playing) = now.as_ref().filter(|_| !self.sent.is_wanted()) else {
                return;
            };
            // A new one each time: the server takes one it dropped no more.
            let source = RtcAudioSource::Native(playing.source.clone());
            let track = LocalAudioTrack::create_audio_track("screen_audio", source);
            let track = LocalTrack::Audio(track);
            self.sent.expect(&track);
            track
        };
        let (room, sent) = (room.clone(), self.sent.clone());
        // Not ended with the share: only when it's done is it known what to take out.
        tokio::spawn(async move {
            let published = sent.publish_expected(&room, track, publish_options());
            if let Err(e) = published.await {
                tracing::warn!("sharing without sound: {e}");
            }
        });
    }

    fn lock(&self) -> MutexGuard<'_, Option<Playing>> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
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
