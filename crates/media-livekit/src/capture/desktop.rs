//! The SDK's desktop capturer (libwebrtc's): what the app shares with on Windows and
//! Linux. Windows Graphics Capture there (DXGI duplication as a fallback for screens);
//! PipeWire or X11 on Linux. It builds on macOS too, where the app uses our own
//! ScreenCaptureKit code instead ([`super::mac`]: the SDK's window capturer there is the
//! old CGWindowList one, slower and costlier, docs/research/screen-capture.md §4).
//!
//! It is pull-based: a thread of its own asks for a frame at the share's frame rate.
//! Frames arrive as BGRA in memory and are converted to I420 here, on that thread
//! (libyuv), then scaled down if the source grew past the share's size.
//!
//! Not yet run on Windows or Linux: the first measurements belong to #25 and #26
//! (frame rate and CPU at 1080p60, and the watcher's H.264 decoder).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livekit::webrtc::desktop_capturer::{
    CaptureError as SdkError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
    DesktopFrame,
};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::prelude::{I420Buffer, VideoBuffer as _};
use yapp_client_core::call::{ShareEnd, ShareTarget};

use super::{Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, fit_within};

/// How long finding the source and its first frame may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// Between asks for the first frame (Windows Graphics Capture has none at once).
const PROBE_EVERY: Duration = Duration::from_millis(20);
/// Frames asked for a second.
const FPS: u32 = 60;

/// Captures with the SDK's desktop capturer.
#[derive(Debug, Default, Clone, Copy)]
pub struct DesktopCapture;

impl ScreenSource for DesktopCapture {
    fn open(&self, target: ShareTarget) -> Result<Box<dyn OpenSource>, CaptureError> {
        // The capturer lives on its own thread from start to end: libwebrtc calls back
        // on the thread that asks for frames, and the capturer isn't `Send`.
        let (opened, open) = mpsc::channel();
        let (start, starting) = mpsc::channel();
        std::thread::Builder::new()
            .name("yapp-desktop-capture".into())
            .spawn(move || run(target, &opened, &starting))
            .map_err(|e| CaptureError::Failed(format!("couldn't start capturing: {e}")))?;
        let size = open
            .recv_timeout(OPEN_TIMEOUT)
            .map_err(|_| CaptureError::Failed("the capturer didn't start".into()))??;
        Ok(Box::new(Opened { size, start }))
    }
}

/// Starts capture on the capturer's thread; dropped unstarted, the thread ends.
struct Opened {
    size: FrameSize,
    start: mpsc::Sender<(FrameOut, Arc<AtomicBool>)>,
}

impl OpenSource for Opened {
    fn size(&self) -> FrameSize {
        self.size
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        self.start
            .send((out, stop.clone()))
            .map_err(|_| CaptureError::Failed("the capturer stopped".into()))?;
        Ok(Capture::new(StopOnDrop(stop)))
    }
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// What the capturer's callback and its thread share.
#[derive(Default)]
struct Shared {
    /// The source's size, from its first frame.
    size: Option<FrameSize>,
    /// Where frames go, once started.
    out: Option<FrameOut>,
    /// The capturer can't go on (the window closed).
    gone: bool,
}

/// The capturer's thread: find `target`, say its size on `opened`, then capture once
/// told to on `start`, until stopped.
fn run(
    target: ShareTarget,
    opened: &mpsc::Sender<Result<FrameSize, CaptureError>>,
    start: &mpsc::Receiver<(FrameOut, Arc<AtomicBool>)>,
) {
    let (kind, id) = match target {
        ShareTarget::Window(id) => (DesktopCaptureSourceType::Window, id),
        ShareTarget::Screen(id) => (DesktopCaptureSourceType::Screen, id),
    };
    let mut options = DesktopCapturerOptions::new(kind);
    options.set_include_cursor(true);
    // The system picker is slice 3's, through our own code; here sources come by id.
    #[cfg(target_os = "macos")]
    options.set_sck_system_picker(false);
    let Some(mut capturer) = DesktopCapturer::new(options) else {
        let _ = opened.send(Err(CaptureError::Failed(
            "this system can't capture windows or screens".into(),
        )));
        return;
    };
    // Only the source asked for is looked at; nothing else in the list is kept.
    let Some(source) = capturer
        .get_source_list()
        .into_iter()
        .find(|s| s.id() == id)
    else {
        let _ = opened.send(Err(CaptureError::NotFound));
        return;
    };
    let shared = Arc::new(Mutex::new(Shared::default()));
    let on_frame = shared.clone();
    let mut i420 = None;
    capturer.start_capture(Some(source), move |result| {
        let mut shared = on_frame.lock().unwrap_or_else(|p| p.into_inner());
        captured(&mut shared, result, &mut i420);
    });

    let lock = || shared.lock().unwrap_or_else(|p| p.into_inner());
    let deadline = Instant::now() + OPEN_TIMEOUT;
    let size = loop {
        capturer.capture_frame();
        let now = lock();
        if let Some(size) = now.size {
            break Ok(size);
        }
        if now.gone {
            break Err(CaptureError::NotFound);
        }
        drop(now);
        if Instant::now() >= deadline {
            break Err(CaptureError::Failed("no picture came from it".into()));
        }
        std::thread::sleep(PROBE_EVERY);
    };
    let failed = size.is_err();
    if opened.send(size).is_err() || failed {
        return;
    }
    let Ok((out, stop)) = start.recv() else {
        return;
    };
    lock().out = Some(out);

    let every = Duration::from_secs(1) / FPS;
    let mut next = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        // Grabs and calls back before returning.
        capturer.capture_frame();
        if lock().gone {
            return;
        }
        next += every;
        match next.checked_duration_since(Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            None => next = Instant::now(),
        }
    }
}

/// One answer from the capturer: note its size, and send it on once started.
fn captured(
    shared: &mut Shared,
    result: Result<DesktopFrame, SdkError>,
    i420: &mut Option<I420Buffer>,
) {
    let frame = match result {
        Ok(frame) => frame,
        // Nothing new yet, or a hiccup: the next ask may bring one.
        Err(SdkError::Temporary) => return,
        // The window closed or the screen went: it won't come back.
        Err(SdkError::Permanent) => {
            shared.gone = true;
            if let Some(out) = &shared.out {
                out.ended(ShareEnd::SourceClosed);
            }
            return;
        }
    };
    let (Ok(width), Ok(height)) = (u32::try_from(frame.width()), u32::try_from(frame.height()))
    else {
        return;
    };
    if width < 2 || height < 2 {
        return;
    }
    shared.size.get_or_insert(FrameSize { width, height });
    let Some(out) = &shared.out else {
        return;
    };
    // Reuse the last frame's buffer when the size is the same.
    let mut buffer = i420
        .take()
        .filter(|b: &I420Buffer| b.width() == width && b.height() == height)
        .unwrap_or_else(|| I420Buffer::new(width, height));
    let (stride_y, stride_u, stride_v) = buffer.strides();
    let (y, u, v) = buffer.data_mut();
    // libwebrtc's desktop frames are BGRA in memory, which libyuv calls ARGB.
    yuv_helper::argb_to_i420(
        frame.data(),
        frame.stride(),
        y,
        stride_y,
        u,
        stride_u,
        v,
        stride_v,
        width as i32,
        height as i32,
    );
    let fit = fit_within(FrameSize { width, height }, out.size());
    if fit.width == width && fit.height == height {
        out.frame(&buffer);
        *i420 = Some(buffer);
    } else {
        out.frame(buffer.scale(fit.width as i32, fit.height as i32));
        *i420 = Some(buffer);
    }
}
