//! The one door to a camera's track (camera plan, "Effects → One door").
//!
//! The track's video source is owned here and nowhere else: a camera gets a
//! [`CameraIn`], which only takes frames in, and every frame passes through
//! [`Stage::push`] on its way to the source. So whatever the stage does to frames (blur
//! and backgrounds, slice 5: nothing before the first mask, never the raw picture) holds
//! for everything sent, as a property of the types. For now frames pass straight
//! through. No other file in this crate names the source's type for a camera (a test in
//! `super` checks).

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::prelude::LocalVideoTrack;
use livekit::webrtc::prelude::{VideoBuffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use yapp_client_core::call::CaptureEnd;

use crate::capture::{FrameSize, Preview};

/// Where a camera's frames go before the track.
pub(crate) struct Stage {
    source: NativeVideoSource,
    size: FrameSize,
    /// Where your own camera is drawn for you, from what is sent.
    preview: Preview,
}

impl Stage {
    /// A stage for frames up to `size`, and the track it alone feeds.
    pub(crate) fn new(size: FrameSize, preview: Preview) -> (Arc<Stage>, LocalVideoTrack) {
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        // `false`: a camera, which libwebrtc encodes for motion over sharpness.
        let source = NativeVideoSource::new(resolution, false);
        let track =
            LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source.clone()));
        let stage = Arc::new(Stage {
            source,
            size,
            preview,
        });
        (stage, track)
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

    /// One frame, captured now, on its way to the track and your own view.
    fn push<T: AsRef<dyn VideoBuffer>>(&self, buffer: T) {
        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            // Zero: libwebrtc stamps it with the time it arrives.
            timestamp_us: 0,
            frame_metadata: None,
            buffer,
        };
        self.source.capture_frame(&frame);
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
