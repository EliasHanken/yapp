//! Our own ScreenCaptureKit capture, what the app shares with on macOS (from the spike,
//! docs/research/screen-capture.md). An `SCStream` delivers IOSurface-backed NV12
//! (`420f`) `CVPixelBuffer`s, which go to libwebrtc as native buffers and from there to
//! VideoToolbox's H.264 encoder: no copy and no conversion on the CPU. libwebrtc 0.5's
//! own window capturer on macOS is the older CGWindowList one, which grabs BGRA on the
//! CPU and cost more on every count in the spike.
//!
//! Permission: a window of this process needs none (macOS 14.4's
//! `getCurrentProcessShareableContent`). Anything else needs Screen Recording; it is
//! looked for only when already granted (`CGPreflightScreenCaptureAccess`, which never
//! prompts), and refused with [`CaptureError::NotPermitted`] otherwise. The system
//! picker, which needs no permission, is slice 3's.
//!
//! While a share runs, App Nap is held off ([`KeepAwake`]): with the screen locked or the
//! app hidden, macOS slowed a sharing process to about 8 frames a second after ~28 s.
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use livekit::webrtc::video_frame::native::NativeBuffer;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGPreflightScreenCaptureAccess, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSError, NSObject, NSObjectProtocol, NSOperatingSystemVersion,
    NSProcessInfo, NSString,
};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamErrorCode, SCStreamOutput, SCStreamOutputType,
};
use yapp_client_core::call::{ShareEnd, ShareTarget};

use super::{Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, fit_within};

/// `'420f'`: NV12, full range, which both VideoToolbox and GPUI's `surface` take as is.
const NV12_FULL_RANGE: u32 = u32::from_be_bytes(*b"420f");
/// Frames a second, at most.
const FPS: i32 = 60;
/// Frames ScreenCaptureKit may hold for us before dropping; the spike's choice.
const QUEUE_DEPTH: isize = 5;
/// ScreenCaptureKit answers within a moment; past this it won't.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// Captures with ScreenCaptureKit (macOS 14.4 and later).
#[derive(Debug, Default, Clone, Copy)]
pub struct ScreenCaptureKit;

impl ScreenSource for ScreenCaptureKit {
    fn open(&self, target: ShareTarget) -> Result<Box<dyn OpenSource>, CaptureError> {
        let at_least = NSOperatingSystemVersion {
            majorVersion: 14,
            minorVersion: 4,
            patchVersion: 0,
        };
        if !NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(at_least) {
            return Err(CaptureError::Failed(
                "sharing needs macOS 14.4 or later".into(),
            ));
        }
        let filter = match target {
            ShareTarget::Window(id) => window_filter(id)?,
            ShareTarget::Screen(id) => screen_filter(id)?,
            // macOS's own picker (SCContentSharingPicker) comes with the share UI.
            ShareTarget::SystemPicker => {
                return Err(CaptureError::Failed(
                    "the system picker isn't available on macOS yet".into(),
                ));
            }
        };
        // SAFETY: a class method of ScreenCaptureKit (macOS 14+) on a valid filter.
        let info = unsafe { SCShareableContent::infoForFilter(&filter) };
        // SAFETY: plain getters on the object just returned.
        let (rect, scale) = unsafe { (info.contentRect(), f64::from(info.pointPixelScale())) };
        let size =
            in_pixels(rect.size.width, rect.size.height, scale).ok_or(CaptureError::NotFound)?;
        let window = match target {
            ShareTarget::Window(id) => u32::try_from(id).ok(),
            ShareTarget::Screen(_) | ShareTarget::SystemPicker => None,
        };
        Ok(Box::new(Opened {
            filter,
            size,
            window,
        }))
    }
}

/// How often a shared window is looked for.
const WINDOW_CHECK: Duration = Duration::from_millis(500);

/// Ends the share once window `id` is gone, until the returned sender is dropped.
///
/// ScreenCaptureKit doesn't say when a captured window closes: the stream just stops
/// delivering frames (seen in tests/capture_mac.rs). So the window server is asked twice
/// a second whether the window still exists. That asks only for a window's existence,
/// which needs no permission and never prompts.
fn watch_window(id: u32, out: FrameOut) -> mpsc::Sender<()> {
    let (stop, stopped) = mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("yapp-share-window".into())
        .spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(WINDOW_CHECK) {
                if !window_exists(id) {
                    out.ended(ShareEnd::SourceClosed);
                    return;
                }
            }
        })
        .map_err(|e| tracing::warn!("can't watch the shared window: {e}"))
        .ok();
    stop
}

fn window_exists(id: u32) -> bool {
    CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)
        .is_some_and(|windows| windows.count() > 0)
}

/// A size in points, in pixels: `None` when there is nothing to see (a window not on
/// screen yet, or minimised, has no size).
fn in_pixels(width: f64, height: f64, scale: f64) -> Option<FrameSize> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let pixels = |points: f64| (points * scale).round().max(2.0) as u32;
    Some(FrameSize {
        width: pixels(width),
        height: pixels(height),
    })
}

/// The filter for window `id`: this process's own windows first, which need no
/// permission; others only with Screen Recording already granted.
fn window_filter(id: u64) -> Result<Retained<SCContentFilter>, CaptureError> {
    let pid = std::process::id() as i32;
    let own = shareable(Shareable::ThisProcess)?;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    let ours = unsafe { own.windows() }.iter().find(|w| unsafe {
        u64::from(w.windowID()) == id
            && w.owningApplication()
                .is_some_and(|app| app.processID() == pid)
    });
    let window = match ours {
        Some(window) => window,
        None => {
            if !CGPreflightScreenCaptureAccess() {
                return Err(CaptureError::NotPermitted);
            }
            let all = shareable(Shareable::Everything)?;
            // SAFETY: as above.
            let found = unsafe { all.windows() }
                .iter()
                .find(|w| u64::from(unsafe { w.windowID() }) == id);
            found.ok_or(CaptureError::NotFound)?
        }
    };
    // SAFETY: a standard initialiser with a window ScreenCaptureKit gave us.
    Ok(unsafe {
        SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
    })
}

/// The filter for display `id`, all of it but this app's own windows: your messages and
/// the share you are watching (which would show itself, smaller and smaller) don't go
/// out. Needs Screen Recording, already granted.
fn screen_filter(id: u64) -> Result<Retained<SCContentFilter>, CaptureError> {
    if !CGPreflightScreenCaptureAccess() {
        return Err(CaptureError::NotPermitted);
    }
    let all = shareable(Shareable::Everything)?;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    let display = unsafe { all.displays() }
        .iter()
        .find(|d| u64::from(unsafe { d.displayID() }) == id)
        .ok_or(CaptureError::NotFound)?;
    let pid = std::process::id() as i32;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    let ours: Vec<_> = unsafe { all.applications() }
        .iter()
        .filter(|app| unsafe { app.processID() } == pid)
        .collect();
    // SAFETY: a standard initialiser with a display and applications ScreenCaptureKit
    // gave us.
    Ok(unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::from_retained_slice(&ours),
            &NSArray::new(),
        )
    })
}

enum Shareable {
    /// This process's own windows: no permission needed.
    ThisProcess,
    /// Every window and display: needs Screen Recording.
    Everything,
}

fn shareable(which: Shareable) -> Result<Retained<SCShareableContent>, CaptureError> {
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes a valid content object, or an error, or null.
            let result = unsafe {
                match (Retained::retain(content), error.as_ref()) {
                    (Some(content), _) => Ok(content),
                    (None, Some(e)) => Err(e.localizedDescription().to_string()),
                    (None, None) => Err("ScreenCaptureKit said nothing".to_owned()),
                }
            };
            let _ = tx.send(result);
        },
    );
    // SAFETY: the runtime copies the block, which owns everything it uses.
    unsafe {
        match which {
            Shareable::ThisProcess => {
                SCShareableContent::getCurrentProcessShareableContentWithCompletionHandler(&handler)
            }
            Shareable::Everything => {
                SCShareableContent::getShareableContentWithCompletionHandler(&handler)
            }
        }
    }
    rx.recv_timeout(ANSWER_TIMEOUT)
        .map_err(|_| CaptureError::Failed("ScreenCaptureKit didn't answer".into()))?
        .map_err(CaptureError::Failed)
}

/// A window or display found.
struct Opened {
    filter: Retained<SCContentFilter>,
    size: FrameSize,
    /// The window's number, when sharing a window.
    window: Option<u32>,
}

// SAFETY: an SCContentFilter is immutable once made, and ScreenCaptureKit takes it on
// any thread.
unsafe impl Send for Opened {}

impl OpenSource for Opened {
    fn size(&self) -> FrameSize {
        self.size
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let size = fit_within(self.size, out.size());
        // SAFETY: standard ScreenCaptureKit set-up with valid objects, as in the spike.
        unsafe {
            let config = SCStreamConfiguration::new();
            config.setWidth(size.width as usize);
            config.setHeight(size.height as usize);
            config.setScalesToFit(true);
            config.setPreservesAspectRatio(true);
            config.setMinimumFrameInterval(CMTime::new(1, FPS));
            config.setPixelFormat(NV12_FULL_RANGE);
            config.setQueueDepth(QUEUE_DEPTH);
            config.setShowsCursor(true);
            config.setIgnoreShadowsSingleWindow(true);

            let delegate = StreamDelegate::new(out.clone());
            let out_for_watch = out.clone();
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &self.filter,
                &config,
                Some(ProtocolObject::from_ref(&*delegate)),
            );
            let output = StreamOutput::new(out);
            let queue = DispatchQueue::new("dev.yapp.share.capture", None);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|e| CaptureError::Failed(e.localizedDescription().to_string()))?;

            let (tx, rx) = mpsc::channel();
            let started = RcBlock::new(move |error: *mut NSError| {
                let _ = tx.send(error.as_ref().map(|e| e.localizedDescription().to_string()));
            });
            stream.startCaptureWithCompletionHandler(Some(&started));
            match rx.recv_timeout(ANSWER_TIMEOUT) {
                Ok(None) => {}
                Ok(Some(why)) => return Err(CaptureError::Failed(why)),
                Err(_) => {
                    stream.stopCaptureWithCompletionHandler(None);
                    return Err(CaptureError::Failed("capture didn't start".into()));
                }
            }
            let _gone = self.window.map(|id| watch_window(id, out_for_watch));
            Ok(Capture::new(Running {
                stream,
                _output: output,
                _delegate: delegate,
                _queue: queue,
                _gone,
            }))
        }
    }
}

/// A stream capturing; stopped when dropped.
struct Running {
    stream: Retained<SCStream>,
    _output: Retained<StreamOutput>,
    _delegate: Retained<StreamDelegate>,
    _queue: DispatchRetained<DispatchQueue>,
    /// Stops watching for the window to close, when dropped.
    _gone: Option<mpsc::Sender<()>>,
}

// SAFETY: SCStream is thread safe (it is driven from its own queues); the output and
// delegate only hold a `FrameOut`, which is `Send + Sync`; dispatch queues are thread
// safe.
unsafe impl Send for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: stopping a stream we started; no completion handler.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

pub struct OutputIvars {
    out: FrameOut,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappShareStreamOutput"]
    #[ivars = OutputIvars]
    struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind != SCStreamOutputType::Screen {
                return;
            }
            // Frames with nothing new ("idle") carry no image.
            // SAFETY: a sample buffer ScreenCaptureKit handed us, valid for this call.
            let Some(image) = (unsafe { sample.image_buffer() }) else {
                return;
            };
            // libwebrtc takes over one reference (it releases it when done), so it gets
            // ours.
            let raw = CFRetained::into_raw(image);
            // SAFETY: a valid CVPixelBuffer whose +1 reference we hand over.
            let buffer = unsafe { NativeBuffer::from_cv_pixel_buffer(raw.as_ptr().cast()) };
            self.ivars().out.frame(buffer);
        }
    }
);

impl StreamOutput {
    fn new(out: FrameOut) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputIvars { out });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

pub struct DelegateIvars {
    out: FrameOut,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappShareStreamDelegate"]
    #[ivars = DelegateIvars]
    struct StreamDelegate;

    unsafe impl NSObjectProtocol for StreamDelegate {}

    unsafe impl SCStreamDelegate for StreamDelegate {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            let code = SCStreamErrorCode(error.code());
            tracing::info!(code = code.0, "ScreenCaptureKit stopped the share");
            let why = if code == SCStreamErrorCode::UserStopped {
                // From the system's own sharing control in the menu bar.
                ShareEnd::Stopped
            } else if code == SCStreamErrorCode::NoCaptureSource {
                ShareEnd::SourceClosed
            } else {
                ShareEnd::Failed(error.localizedDescription().to_string())
            };
            self.ivars().out.ended(why);
        }
    }
);

impl StreamDelegate {
    fn new(out: FrameOut) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars { out });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// Holds App Nap off while it lives.
pub(crate) struct KeepAwake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl KeepAwake {
    pub(crate) fn new(reason: &str) -> Self {
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical,
            &NSString::from_str(reason),
        );
        KeepAwake(activity)
    }
}

// SAFETY: an activity token is an opaque object NSProcessInfo hands out and takes back,
// from any thread.
unsafe impl Send for KeepAwake {}
unsafe impl Sync for KeepAwake {}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: ending the activity this token began.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_in_points_is_counted_in_pixels() {
        let size = |width, height| Some(FrameSize { width, height });
        assert_eq!(in_pixels(640.0, 392.0, 1.0), size(640, 392));
        assert_eq!(in_pixels(640.0, 392.0, 2.0), size(1280, 784));
        assert_eq!(in_pixels(100.4, 50.6, 1.0), size(100, 51));
        assert_eq!(in_pixels(0.6, 0.6, 1.0), size(2, 2), "never under 2x2");
        assert_eq!(in_pixels(0.0, 0.0, 2.0), None, "nothing on screen");
        assert_eq!(in_pixels(640.0, 0.0, 2.0), None);
    }
}
