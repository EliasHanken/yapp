//! Screen sharing in a LiveKit call (M2b slice 2): your share published as a
//! `screen_share` track ([`Sharer`]), and others' received only while watched
//! ([`watch`]).
//!
//! How a share is encoded, and why: [`encoding`].

mod encoding;
pub(crate) mod watch;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use livekit::options::{TrackPublishOptions, VideoCodec, VideoEncoding};
use livekit::prelude::*;
use livekit::webrtc::rtp_parameters::DegradationPreference;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use tokio::sync::Mutex;
use yapp_client_core::call::{CallError, CallEvent, CallEvents, ShareTarget};

use crate::capture::{Capture, CaptureError, FrameOut, FrameSize, ScreenSource};
use encoding::{ScreenEncoding, screen_encoding};
#[cfg(target_os = "macos")]
pub use watch::{PixelBuffer, pixel_buffer};

/// Your share in one call: at most one at a time.
pub(crate) struct Sharer {
    screens: Arc<dyn ScreenSource>,
    events: CallEvents,
    /// Held while starting or stopping, so those run one at a time and in order.
    now: Arc<Mutex<Option<Published>>>,
    /// Counts shares, so a late word from an old capture doesn't end the next one.
    shares: Arc<AtomicU64>,
}

/// A share that is up.
struct Published {
    publication: LocalTrackPublication,
    /// Dropping it stops capturing.
    _capture: Capture,
    /// App Nap held off for as long as the share runs.
    #[cfg(target_os = "macos")]
    _awake: crate::capture::mac::KeepAwake,
}

impl Sharer {
    pub(crate) fn new(screens: Arc<dyn ScreenSource>, events: CallEvents) -> Self {
        Sharer {
            screens,
            events,
            now: Arc::default(),
            shares: Arc::default(),
        }
    }

    /// Share `target` into `room`, in place of what is shared now. Runs to the end even
    /// if the caller stops waiting, so a stop that follows finds it finished.
    pub(crate) fn share(
        &self,
        room: Arc<Room>,
        target: ShareTarget,
    ) -> impl Future<Output = Result<(), CallError>> + Send + 'static {
        let (now, screens, events, shares) = (
            self.now.clone(),
            self.screens.clone(),
            self.events.clone(),
            self.shares.clone(),
        );
        let starting = tokio::spawn(async move {
            let mut now = now.lock().await;
            if let Some(old) = now.take() {
                unpublish(&room, old).await;
            }
            let share = shares.fetch_add(1, Ordering::SeqCst) + 1;
            let ended_by = shares.clone();
            let ended = move |why| {
                // Only for the share still up: a stopped one's capture may say so late.
                if ended_by.load(Ordering::SeqCst) == share {
                    events.send(CallEvent::ShareEnded(why));
                }
            };
            let published = publish(&room, screens, target, ended).await?;
            // The call closed while this started (`drop_share` couldn't reach it).
            if shares.load(Ordering::SeqCst) != share {
                unpublish(&room, published).await;
                return Err(CallError::Share(
                    "the call ended while sharing started".into(),
                ));
            }
            *now = Some(published);
            Ok(())
        });
        async move {
            starting
                .await
                .map_err(|e| CallError::Share(format!("starting the share stopped: {e}")))?
        }
    }

    /// Stop the share, if there is one.
    pub(crate) fn stop(&self, room: Arc<Room>) -> impl Future<Output = ()> + Send + 'static {
        let (now, shares) = (self.now.clone(), self.shares.clone());
        let stopping = tokio::spawn(async move {
            let mut now = now.lock().await;
            shares.fetch_add(1, Ordering::SeqCst);
            if let Some(old) = now.take() {
                unpublish(&room, old).await;
            }
        });
        async move {
            let _ = stopping.await;
        }
    }

    /// Stop capturing at once, without telling the room (it is closing).
    pub(crate) fn drop_share(&self) {
        self.shares.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut now) = self.now.try_lock() {
            now.take();
        }
    }
}

/// Find `target`, publish its track, then start capturing into it.
async fn publish(
    room: &Room,
    screens: Arc<dyn ScreenSource>,
    target: ShareTarget,
    ended: impl Fn(yapp_client_core::call::ShareEnd) + Send + Sync + 'static,
) -> Result<Published, CallError> {
    // Finding a window asks the window server: not on an async worker.
    let opened = tokio::task::spawn_blocking(move || screens.open(target))
        .await
        .map_err(|e| CallError::Share(format!("finding it stopped: {e}")))?
        .map_err(capture_error)?;
    let size = opened.size();
    let encoding = screen_encoding(size.width, size.height);
    let resolution = VideoResolution {
        width: encoding.width,
        height: encoding.height,
    };
    // `true`: screen content, which libwebrtc encodes for sharpness over motion.
    let source = NativeVideoSource::new(resolution, true);
    let track =
        LocalVideoTrack::create_video_track("screen", RtcVideoSource::Native(source.clone()));
    let publication = room
        .local_participant()
        .publish_track(LocalTrack::Video(track), publish_options(encoding))
        .await
        .map_err(|e| CallError::Share(format!("couldn't send the share: {e}")))?;
    let out = FrameOut::new(
        source,
        FrameSize {
            width: encoding.width,
            height: encoding.height,
        },
        ended,
    );
    // Starting capture waits for ScreenCaptureKit's answer: not on an async worker.
    let capture = tokio::task::spawn_blocking(move || opened.start(out))
        .await
        .map_err(|e| CallError::Share(format!("starting capture stopped: {e}")));
    let capture = match capture.and_then(|c| c.map_err(capture_error)) {
        Ok(capture) => capture,
        Err(e) => {
            let _ = room
                .local_participant()
                .unpublish_track(&publication.sid())
                .await;
            return Err(e);
        }
    };
    tracing::info!(
        width = encoding.width,
        height = encoding.height,
        max_bitrate = encoding.max_bitrate,
        "sharing"
    );
    Ok(Published {
        publication,
        _capture: capture,
        #[cfg(target_os = "macos")]
        _awake: crate::capture::mac::KeepAwake::new("sharing your screen in a call"),
    })
}

/// Stop capturing, then take the track out of the room.
async fn unpublish(room: &Room, share: Published) {
    let Published {
        publication,
        _capture: capture,
        ..
    } = share;
    drop(capture);
    if let Err(e) = room
        .local_participant()
        .unpublish_track(&publication.sid())
        .await
    {
        tracing::debug!(error = %e, "taking the share out of the room");
    }
}

/// How a share is published (see [`encoding`] for why).
fn publish_options(encoding: ScreenEncoding) -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::Screenshare,
        video_codec: VideoCodec::H264,
        video_encoding: Some(VideoEncoding {
            max_bitrate: encoding.max_bitrate,
            max_framerate: encoding.max_fps,
        }),
        simulcast: false,
        degradation_preference: Some(DegradationPreference::MaintainResolution),
        ..Default::default()
    }
}

fn capture_error(e: CaptureError) -> CallError {
    CallError::Share(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_published_as_one_h264_layer_that_keeps_its_resolution() {
        let options = publish_options(screen_encoding(1920, 1080));
        assert_eq!(options.source, TrackSource::Screenshare);
        assert!(matches!(options.video_codec, VideoCodec::H264));
        assert!(!options.simulcast);
        assert_eq!(
            options.degradation_preference,
            Some(DegradationPreference::MaintainResolution)
        );
        let encoding = options.video_encoding.unwrap();
        assert_eq!(encoding.max_framerate, 60.0);
        assert_eq!(encoding.max_bitrate, 6_000_000);
    }
}
