//! Our own ScreenCaptureKit capture of one window of this process.
//!
//! libwebrtc 0.5's desktop capturer uses ScreenCaptureKit only for displays and for the
//! system picker; its window capturer is the older CGWindowList one (see the research
//! doc). This is the window path the app would need instead: an `SCStream` on one
//! window, delivering IOSurface-backed NV12 `CVPixelBuffer`s that go to libwebrtc as
//! native buffers, with no copy or conversion on the CPU.
//!
//! It refuses any window that isn't this process's own: it asks ScreenCaptureKit only
//! for this process's shareable content (`getCurrentProcessShareableContent`, macOS
//! 14.4+), then checks the window's owning PID as well.

use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::CVPixelBuffer;
use objc2_foundation::{NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
    SCStreamOutputType,
};

/// `'420f'`: NV12, full range, which both VideoToolbox and GPUI's surface take as is.
pub const NV12_FULL_RANGE: u32 = u32::from_be_bytes(*b"420f");

type OnFrame = Box<dyn Fn(CFRetained<CVPixelBuffer>) + Send + Sync>;

pub struct OutputIvars {
    on_frame: OnFrame,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappSpikeStreamOutput"]
    #[ivars = OutputIvars]
    pub struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind != SCStreamOutputType::Screen {
                return;
            }
            // Frames whose status is "idle" (nothing changed) carry no image.
            // SAFETY: a sample buffer ScreenCaptureKit handed us, valid for this call.
            if let Some(image) = unsafe { sample.image_buffer() } {
                (self.ivars().on_frame)(image);
            }
        }
    }
);

impl StreamOutput {
    fn new(on_frame: OnFrame) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputIvars { on_frame });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// A running capture; capture stops when it is dropped.
pub struct Capture {
    stream: Retained<SCStream>,
    _output: Retained<StreamOutput>,
    _queue: dispatch2::DispatchRetained<DispatchQueue>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: stopping a stream we started; no completion handler.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

/// Start capturing window `window_id`, which must belong to this process, at
/// `width`×`height` and up to `fps` frames a second. Blocks until capture has started.
pub fn start(window_id: u32, width: usize, height: usize, fps: i32, on_frame: OnFrame) -> Result<Capture> {
    let content = own_shareable_content()?;
    let pid = std::process::id() as i32;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    let window = unsafe { content.windows() }
        .iter()
        .find(|w| unsafe {
            w.windowID() == window_id && w.owningApplication().is_some_and(|app| app.processID() == pid)
        })
        .with_context(|| format!("refusing: window {window_id} is not one of this process's windows"))?;

    // SAFETY: standard ScreenCaptureKit set-up calls with valid objects.
    unsafe {
        let filter = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window);
        let config = SCStreamConfiguration::new();
        config.setWidth(width);
        config.setHeight(height);
        config.setScalesToFit(true);
        config.setMinimumFrameInterval(CMTime::new(1, fps));
        config.setPixelFormat(NV12_FULL_RANGE);
        config.setQueueDepth(5);
        config.setShowsCursor(false);
        config.setIgnoreShadowsSingleWindow(true);

        let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, None);
        let output = StreamOutput::new(on_frame);
        let queue = DispatchQueue::new("yapp.spike.sck", None);
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*output),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
            .map_err(|e| anyhow::anyhow!("addStreamOutput: {}", e.localizedDescription()))?;

        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |error: *mut NSError| {
            let result = error.as_ref().map(|e| e.localizedDescription().to_string());
            let _ = tx.send(result);
        });
        stream.startCaptureWithCompletionHandler(Some(&done));
        match rx.recv_timeout(Duration::from_secs(10)).context("startCapture timed out")? {
            None => {}
            Some(error) => bail!("startCapture failed: {error}"),
        }
        Ok(Capture { stream, _output: output, _queue: queue })
    }
}

fn own_shareable_content() -> Result<Retained<SCShareableContent>> {
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes either a valid content object or an error.
        let result = unsafe {
            match (Retained::retain(content), error.as_ref()) {
                (Some(content), _) => Ok(content),
                (None, Some(e)) => Err(e.localizedDescription().to_string()),
                (None, None) => Err("no content and no error".to_string()),
            }
        };
        let _ = tx.send(result);
    });
    // SAFETY: the handler outlives the call (RcBlock is copied by the runtime).
    unsafe { SCShareableContent::getCurrentProcessShareableContentWithCompletionHandler(&handler) };
    rx.recv_timeout(Duration::from_secs(10))
        .context("shareable content timed out")?
        .map_err(|e| anyhow::anyhow!("shareable content: {e}"))
}
