//! Where a screen share's frames come from (M2b slice 2): one small interface,
//! [`ScreenSource`], with one implementation per way of capturing.
//!
//! - [`platform`]: what the app uses. On macOS our own ScreenCaptureKit capture
//!   ([`mac`]): IOSurface-backed NV12 frames straight to the hardware encoder with no
//!   copy. Elsewhere the SDK's desktop capturer ([`desktop`]): Windows Graphics Capture,
//!   PipeWire or X11, BGRA frames converted on the CPU. Why the split: the research in
//!   docs/research/screen-capture.md, sections 4 and 9.
//! - [`TestPattern`]: generated frames, for bots and tests; nothing on screen is read.
//!
//! Capturing never asks the OS for permission. A source that would need a permission
//! not given fails with [`CaptureError::NotPermitted`]; asking is the app's job, with
//! the person there (slice 3).

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub mod desktop;
#[cfg(target_os = "macos")]
pub mod mac;
mod pattern;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::prelude::{VideoBuffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use yapp_client_core::call::{ShareEnd, ShareSource, ShareSupport, ShareTarget};

pub use pattern::TestPattern;

/// A picture's size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSize {
    pub width: u32,
    pub height: u32,
}

/// `size` scaled down to fit inside `max`, keeping its shape, never up. Both sides are
/// even (H.264's colour planes are half the size each way) and at least 2.
pub(crate) fn fit_within(size: FrameSize, max: FrameSize) -> FrameSize {
    let (w, h) = (u64::from(size.width.max(1)), u64::from(size.height.max(1)));
    let (max_w, max_h) = (u64::from(max.width), u64::from(max.height));
    // Scale by whichever side is tighter, as the fraction `num / den`.
    let (num, den) = if w <= max_w && h <= max_h {
        (1, 1)
    } else if max_w * h <= max_h * w {
        (max_w, w)
    } else {
        (max_h, h)
    };
    let even = |side: u64| {
        u32::try_from((side * num / den) & !1)
            .unwrap_or(u32::MAX)
            .max(2)
    };
    FrameSize {
        width: even(w),
        height: even(h),
    }
}

/// Captures windows and screens.
pub trait ScreenSource: Send + Sync + fmt::Debug {
    /// What it can share, and how the person picks. Quick, and never asks the OS for a
    /// permission.
    fn support(&self) -> ShareSupport;

    /// The windows and screens to offer in the app's own picker; none where the system
    /// picks. May block (call it off the async workers). Never captures anything and
    /// never brings up a permission prompt.
    fn sources(&self) -> Result<Vec<ShareSource>, CaptureError> {
        Ok(Vec::new())
    }

    /// Find `target` and say how big its frames are, without capturing yet. Called only
    /// when the person starts a share: for [`ShareTarget::SystemPicker`] it shows the
    /// system's picker and waits for their choice. May block (call it off the async
    /// workers). Must never bring up a permission prompt.
    fn open(&self, target: ShareTarget) -> Result<Box<dyn OpenSource>, CaptureError>;
}

/// A window or screen found, not captured yet.
pub trait OpenSource: Send {
    /// Its size now, in pixels.
    fn size(&self) -> FrameSize;

    /// Capture it into `out`, scaled to fit [`FrameOut::size`], until the [`Capture`] is
    /// dropped. If capture stops by itself (the window closed), say so with
    /// [`FrameOut::ended`].
    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError>;
}

/// A capture that is running; dropping it stops it.
pub struct Capture {
    _running: Box<dyn Send>,
}

impl Capture {
    /// Capture runs until `running` is dropped.
    pub fn new(running: impl Send + 'static) -> Self {
        Capture {
            _running: Box::new(running),
        }
    }
}

impl fmt::Debug for Capture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Capture")
    }
}

/// A source couldn't be captured.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    /// No such window or screen (any more).
    #[error("that window or screen isn't there")]
    NotFound,
    /// The OS needs a permission for this that hasn't been given (macOS: Screen
    /// Recording). Never asked for here.
    #[error("this needs permission to record the screen")]
    NotPermitted,
    /// Called off before capture started: nothing was picked, or the call ended.
    #[error("sharing was called off")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

/// Where a capture sends its frames: the share's video track. Cheap to clone.
#[derive(Clone)]
pub struct FrameOut {
    source: NativeVideoSource,
    size: FrameSize,
    ended: Arc<dyn Fn(ShareEnd) + Send + Sync>,
    said_ended: Arc<AtomicBool>,
}

impl FrameOut {
    /// Frames go to `source`, at most `size`; `ended` hears once if capture stops by
    /// itself.
    pub fn new(
        source: NativeVideoSource,
        size: FrameSize,
        ended: impl Fn(ShareEnd) + Send + Sync + 'static,
    ) -> Self {
        FrameOut {
            source,
            size,
            ended: Arc::new(ended),
            said_ended: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The largest picture to send; a capture scales its frames to fit.
    pub fn size(&self) -> FrameSize {
        self.size
    }

    /// Send one frame, captured now.
    pub fn frame<T: AsRef<dyn VideoBuffer>>(&self, buffer: T) {
        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            // Zero: libwebrtc stamps it with the time it arrives.
            timestamp_us: 0,
            frame_metadata: None,
            buffer,
        };
        self.source.capture_frame(&frame);
    }

    /// Capture stopped by itself. Said once, however often called.
    pub fn ended(&self, why: ShareEnd) {
        if !self.said_ended.swap(true, Ordering::SeqCst) {
            (self.ended)(why);
        }
    }
}

impl fmt::Debug for FrameOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameOut")
            .field("size", &self.size)
            .finish()
    }
}

/// How this platform captures, for the app.
pub fn platform() -> Arc<dyn ScreenSource> {
    #[cfg(target_os = "macos")]
    return Arc::new(mac::ScreenCaptureKit);
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    return Arc::new(desktop::DesktopCapture);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    return Arc::new(Unsupported);
}

/// Somewhere sharing isn't built.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
#[derive(Debug)]
struct Unsupported;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl ScreenSource for Unsupported {
    fn support(&self) -> ShareSupport {
        ShareSupport::unavailable("Sharing isn't available on this platform yet.")
    }

    fn open(&self, _: ShareTarget) -> Result<Box<dyn OpenSource>, CaptureError> {
        Err(CaptureError::Failed(
            "sharing isn't available on this platform".into(),
        ))
    }
}
