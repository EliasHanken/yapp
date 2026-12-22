//! The one door to a camera's track (camera plan, "Effects → One door").
//!
//! The track's video source is owned here and nowhere else: a camera gets a
//! [`CameraIn`], which only takes frames in, and every frame passes through
//! [`Stage::push`] on its way to the source, and through the camera's [`Effects`] there.
//! So what the effects promise (nothing sent as captured unless the person chose no
//! effect; without a fresh mask, fully blurred) holds for everything sent, as a property
//! of the types. No other file in this crate names the source's type for a camera (a
//! test in `super` checks).

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use livekit::prelude::LocalVideoTrack;
use livekit::webrtc::prelude::{VideoBuffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use yapp_client_core::call::CaptureEnd;

use super::effects::{Applied, Effects};
use crate::capture::{FrameSize, Preview};

/// Where a camera's frames go before the track.
pub(crate) struct Stage {
    /// The track's; `None` for a preview, which has no track to send on.
    source: Option<NativeVideoSource>,
    size: FrameSize,
    /// Where your own camera is drawn for you, from what is sent.
    preview: Preview,
    /// Blur or background, applied to every frame before it's sent.
    effects: Mutex<Effects>,
}

impl Stage {
    /// A stage for frames up to `size`, with `effects`, and the track it alone feeds.
    pub(crate) fn new(
        size: FrameSize,
        preview: Preview,
        effects: Effects,
    ) -> (Arc<Stage>, LocalVideoTrack) {
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        // `false`: a camera, which libwebrtc encodes for motion over sharpness.
        let source = NativeVideoSource::new(resolution, false);
        let track =
            LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source.clone()));
        let stage = Arc::new(Stage {
            source: Some(source),
            size,
            preview,
            effects: Mutex::new(effects),
        });
        (stage, track)
    }

    /// A stage that sends nothing: its frames go through `effects` to `preview` alone.
    pub(crate) fn unsent(size: FrameSize, preview: Preview, effects: Effects) -> Arc<Stage> {
        Arc::new(Stage {
            source: None,
            size,
            preview,
            effects: Mutex::new(effects),
        })
    }

    /// The handle a camera sends into, asked for `fps` frames a second; `ended` hears
    /// once if the camera stops by itself.
    pub(crate) fn input(
        self: &Arc<Self>,
        fps: u32,
        ended: impl Fn(CaptureEnd) + Send + Sync + 'static,
    ) -> CameraIn {
        CameraIn {
            stage: self.clone(),
            fps,
            ended: Arc::new(ended),
            said_ended: Arc::new(AtomicBool::new(false)),
        }
    }

    /// One frame, captured now, through the effects on its way to the track and your
    /// own view.
    fn push<T: AsRef<dyn VideoBuffer>>(&self, buffer: T) {
        let mut effects = self.effects.lock().unwrap_or_else(|p| p.into_inner());
        match effects.apply(buffer.as_ref(), Instant::now()) {
            Applied::AsCaptured => {
                drop(effects);
                self.send(buffer);
            }
            Applied::Made(frame) => {
                let out = frame.to_buffer();
                drop(effects);
                self.send(out);
            }
            Applied::Nothing => {}
        }
    }

    fn send<T: AsRef<dyn VideoBuffer>>(&self, buffer: T) {
        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            // Zero: libwebrtc stamps it with the time it arrives.
            timestamp_us: 0,
            frame_metadata: None,
            buffer,
        };
        if let Some(source) = &self.source {
            source.capture_frame(&frame);
        }
        // After it is on its way to the encoder, so drawing it never delays that.
        self.preview.offer(frame.buffer.as_ref());
    }
}

/// Where a camera sends its frames: into the stage, and nowhere else. Cheap to clone.
#[derive(Clone)]
pub struct CameraIn {
    stage: Arc<Stage>,
    fps: u32,
    ended: Arc<dyn Fn(CaptureEnd) + Send + Sync>,
    said_ended: Arc<AtomicBool>,
}

impl CameraIn {
    /// The largest picture to send; a camera opens at the nearest it offers, and never
    /// scales up.
    pub fn size(&self) -> FrameSize {
        self.stage.size
    }

    /// The frames a second wanted.
    pub fn fps(&self) -> u32 {
        self.fps
    }

    /// Send one frame, captured now.
    pub fn frame<T: AsRef<dyn VideoBuffer>>(&self, buffer: T) {
        self.stage.push(buffer);
    }

    /// The camera stopped by itself. Said once, however often called.
    pub fn ended(&self, why: CaptureEnd) {
        if !self.said_ended.swap(true, Ordering::SeqCst) {
            (self.ended)(why);
        }
    }
}

impl fmt::Debug for CameraIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CameraIn")
            .field("size", &self.stage.size)
            .field("fps", &self.fps)
            .finish()
    }
}
