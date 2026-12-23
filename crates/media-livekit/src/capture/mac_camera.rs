//! The camera on macOS, through AVFoundation (camera plan, "Capture"; slice 4a).
//!
//! Listing goes through a discovery session (built-in, external and Continuity
//! cameras); opening is an `AVCaptureSession` with the device's input and a video data
//! output asked for NV12 (`420f`, as screen capture), late frames discarded, sample
//! buffers on our own dispatch queue and handed to libwebrtc as the `CVPixelBuffer`s
//! they are. The format is the nearest to 720p30 the camera lists ([`choose_format`]),
//! never scaled up; one that lists only bigger pictures is scaled down by the output.
//!
//! Permission: [`MacCamera::permission`] reads `authorizationStatus`, which never asks.
//! Only [`MacCamera::ask`] brings up the system's prompt, and it comes only from the
//! person's click, before anything else is done about their camera. Without
//! `NSCameraUsageDescription` in Info.plist (and, under the hardened runtime, the
//! `com.apple.security.device.camera` entitlement) macOS ends the app on that prompt:
//! both are in `packaging/macos/`.
//!
//! A camera unplugged mid-call, or one another app takes, ends with a
//! [`CaptureEnd`] ([`heard`]); one plugged in shows the next time cameras are listed.
//!
//! None of this runs in the tests that run by default: they cover the decisions as
//! plain data. The ones at the bottom marked `#[ignore]` open the real camera, and are
//! the founder's to run by hand.
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use livekit::webrtc::video_frame::native::NativeBuffer;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
    AVCaptureDeviceFormat, AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureDeviceType,
    AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceWasDisconnectedNotification,
    AVCaptureOutput, AVCaptureSession, AVCaptureSessionErrorKey,
    AVCaptureSessionRuntimeErrorNotification, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVError, AVMediaType, AVMediaTypeVideo,
};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::{CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNotification, NSNotificationCenter, NSNumber, NSObject,
    NSObjectProtocol, NSString,
};
use yapp_client_core::call::{CameraHold, CaptureEnd};

use super::camera::{
    CameraFormat, CameraIn, CameraInfo, CameraPermission, CameraSource, FrameRate, IN_USE,
    choose_format, listed,
};
use super::mac::KeepAwake;
use super::{Capture, CaptureError, FrameSize, fit_within};

/// `'420f'`: NV12, full range, what VideoToolbox and GPUI's `surface` take as is.
const NV12_FULL_RANGE: u32 = u32::from_be_bytes(*b"420f");
/// `'420v'`: NV12, video range, the same to the encoder.
const NV12_VIDEO_RANGE: u32 = u32::from_be_bytes(*b"420v");
/// The longest the prompt is waited on; the person may have walked away.
const ASK_WAIT: Duration = Duration::from_secs(10 * 60);

/// The Mac's cameras.
#[derive(Debug, Clone, Copy, Default)]
pub struct MacCamera;

impl CameraSource for MacCamera {
    fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
        let video = video()?;
        // SAFETY: AVFoundation's class methods, called with valid objects; listing opens
        // nothing and asks nothing.
        unsafe {
            let types = device_types(AVCaptureDeviceTypeBuiltInWideAngleCamera, device_type);
            let session =
                AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
                    &NSArray::from_slice(&types),
                    Some(video),
                    AVCaptureDevicePosition::Unspecified,
                );
            let found = session
                .devices()
                .iter()
                .map(|d| (d.uniqueID().to_string(), d.localizedName().to_string()))
                .collect::<Vec<_>>();
            let default = AVCaptureDevice::defaultDeviceWithMediaType(video)
                .map(|d| d.uniqueID().to_string());
            Ok(listed(found, default.as_deref()))
        }
    }

    fn permission(&self) -> CameraPermission {
        let Ok(video) = video() else {
            return CameraPermission::Denied;
        };
        // SAFETY: reads the status; never prompts.
        permission_from(unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) })
    }

    fn ask(&self) -> CameraPermission {
        let now = self.permission();
        if now != CameraPermission::NotAsked {
            return now;
        }
        let Ok(video) = video() else {
            return CameraPermission::Denied;
        };
        let (tx, rx) = mpsc::channel();
        let answered = RcBlock::new(move |granted: Bool| {
            let _ = tx.send(granted.as_bool());
        });
        // SAFETY: the video media type and a block that only sends on a channel; the
        // handler runs on a queue of AVFoundation's, once.
        unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &answered) };
        match rx.recv_timeout(ASK_WAIT) {
            Ok(true) => CameraPermission::Granted,
            Ok(false) => CameraPermission::Denied,
            Err(_) => self.permission(),
        }
    }

    fn start(
        &self,
        camera: Option<&str>,
        into: CameraIn,
        hold: CameraHold,
    ) -> Result<Capture, CaptureError> {
        match self.permission() {
            CameraPermission::Granted => open(camera, into, hold),
            // Not asked: `ask` comes first, on its own (see CameraSource::start).
            CameraPermission::Denied | CameraPermission::NotAsked => {
                Err(CaptureError::NotPermitted)
            }
        }
    }
}

/// `AVMediaTypeVideo`, there on every macOS we run on.
fn video() -> Result<&'static AVMediaType, CaptureError> {
    // SAFETY: reading an immutable framework constant.
    unsafe { AVMediaTypeVideo }.ok_or_else(|| CaptureError::Failed("no video media type".into()))
}

pub(super) fn permission_from(status: AVAuthorizationStatus) -> CameraPermission {
    match status {
        AVAuthorizationStatus::Authorized => CameraPermission::Granted,
        AVAuthorizationStatus::NotDetermined => CameraPermission::NotAsked,
        // Restricted (by a profile or parental controls) is a no the person can't change
        // here, as a denial is.
        _ => CameraPermission::Denied,
    }
}

/// The device types to list: built-in cameras, external ones (`External` from macOS 14,
/// `ExternalUnknown` before) and Continuity cameras (macOS 14). `lookup` finds a type
/// by its symbol's name, so one this macOS lacks is left out rather than linked.
fn device_types<T: Copy>(builtin: T, lookup: impl Fn(&CStr) -> Option<T>) -> Vec<T> {
    let mut types = vec![builtin];
    types.extend(
        lookup(c"AVCaptureDeviceTypeExternal")
            .or_else(|| lookup(c"AVCaptureDeviceTypeExternalUnknown")),
    );
    types.extend(lookup(c"AVCaptureDeviceTypeContinuityCamera"));
    types
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// `RTLD_DEFAULT`: every image loaded, AVFoundation among them.
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

/// An `AVCaptureDeviceType` constant looked up at run time. Naming the newer ones
/// directly would link them, and the app wouldn't start on a macOS without them
/// (Info.plist allows 11).
fn device_type(name: &CStr) -> Option<&'static AVCaptureDeviceType> {
    // SAFETY: dlsym with a C string; a symbol it finds by one of these names is an
    // `AVCaptureDeviceType` constant, a pointer to an immutable NSString.
    unsafe {
        let symbol = dlsym(RTLD_DEFAULT, name.as_ptr()).cast::<*const AVCaptureDeviceType>();
        if symbol.is_null() {
            return None;
        }
        (*symbol).as_ref()
    }
}

/// What an `AVCaptureDeviceFormat` offers.
///
/// # Safety
/// `format` is a valid video format.
unsafe fn describe(format: &AVCaptureDeviceFormat) -> CameraFormat {
    // SAFETY: a video format's description and frame rate ranges, per the caller.
    unsafe {
        let description = format.formatDescription();
        let dimensions = CMVideoFormatDescriptionGetDimensions(&description);
        let rates = format
            .videoSupportedFrameRateRanges()
            .iter()
            .map(|r| (r.minFrameRate(), r.maxFrameRate()))
            .collect();
        let subtype = description.media_sub_type();
        CameraFormat {
            size: FrameSize {
                width: u32::try_from(dimensions.width).unwrap_or(0),
                height: u32::try_from(dimensions.height).unwrap_or(0),
            },
            rates,
            nv12: subtype == NV12_FULL_RANGE || subtype == NV12_VIDEO_RANGE,
        }
    }
}

/// The pixel format to ask the output for: NV12, full range before video range. An
/// output that lists nothing is asked for full range.
fn pixel_format(available: &[u32]) -> Option<u32> {
    if available.is_empty() {
        return Some(NV12_FULL_RANGE);
    }
    [NV12_FULL_RANGE, NV12_VIDEO_RANGE]
        .into_iter()
        .find(|f| available.contains(f))
}

/// Why a camera couldn't be opened, from AVFoundation's error.
fn start_error(code: isize, said: String) -> CaptureError {
    match AVError(code) {
        AVError::DeviceInUseByAnotherApplication
        | AVError::DeviceLockedForConfigurationByAnotherProcess => {
            CaptureError::Failed(IN_USE.into())
        }
        AVError::DeviceNotConnected | AVError::DeviceWasDisconnected => CaptureError::NotFound,
        AVError::ApplicationIsNotAuthorizedToUseDevice => CaptureError::NotPermitted,
        _ => CaptureError::Failed(said),
    }
}

/// What a running camera hears from the system.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Heard {
    /// A camera, by id, went away.
    Disconnected(String),
    /// The session stopped on an error: its code and what it said.
    RuntimeError(isize, String),
}

/// Whether what was `heard` ends the camera with id `ours`, and why.
fn heard(ours: &str, what: Heard) -> Option<CaptureEnd> {
    match what {
        Heard::Disconnected(id) => (id == ours).then_some(CaptureEnd::SourceClosed),
        Heard::RuntimeError(code, said) => Some(match AVError(code) {
            AVError::DeviceWasDisconnected | AVError::DeviceNotConnected => {
                CaptureEnd::SourceClosed
            }
            AVError::DeviceInUseByAnotherApplication => CaptureEnd::Failed(IN_USE.into()),
            AVError::ApplicationIsNotAuthorizedToUseDevice => {
                CaptureEnd::Failed("YAPP may no longer use the camera".into())
            }
            _ => CaptureEnd::Failed(said),
        }),
    }
}

fn failed(error: &NSError) -> String {
    error.localizedDescription().to_string()
}

/// Open `camera` (or the default) and send its frames `into` the stage. `hold` is let go
/// of once its session has stopped.
fn open(camera: Option<&str>, into: CameraIn, hold: CameraHold) -> Result<Capture, CaptureError> {
    let video = video()?;
    // SAFETY: standard AVFoundation capture set-up with valid objects, as Apple's
    // guides do it; each value passed is one the API lists as valid (the format is one
    // of the device's own, the frame duration one of its ranges', the pixel format one
    // the output lists).
    unsafe {
        let device = match camera {
            Some(id) => AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)),
            None => AVCaptureDevice::defaultDeviceWithMediaType(video),
        }
        .ok_or(CaptureError::NotFound)?;
        let ours = device.uniqueID().to_string();
        let formats = device.formats();
        let described: Vec<CameraFormat> = formats.iter().map(|f| describe(&f)).collect();
        let choice = choose_format(&described, into.size(), into.fps()).ok_or_else(|| {
            CaptureError::Failed("that camera doesn't list any picture it sends".into())
        })?;

        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
            .map_err(|e| start_error(e.code(), failed(&e)))?;
        // Lock the device from here through `startRunning`, its format set: on macOS
        // the session otherwise picks its own format when it starts. A camera that
        // can't be locked (some virtual ones) runs at its own, which the output scales
        // to fit.
        let locked = device.lockForConfiguration().is_ok();
        let delivered = if locked {
            let format = formats.objectAtIndex(choice.format);
            device.setActiveFormat(&format);
            let ranges = format.videoSupportedFrameRateRanges();
            match choice.rate {
                Some(FrameRate::Exactly(fps)) => device.setActiveVideoMinFrameDuration(
                    CMTime::new(1, i32::try_from(fps).unwrap_or(30)),
                ),
                Some(FrameRate::FastestOf(i)) => device
                    .setActiveVideoMinFrameDuration(ranges.objectAtIndex(i).minFrameDuration()),
                Some(FrameRate::SlowestOf(i)) => device
                    .setActiveVideoMinFrameDuration(ranges.objectAtIndex(i).maxFrameDuration()),
                None => {}
            }
            choice.size
        } else {
            tracing::info!("the camera can't be configured: it runs at its own format");
            fit_within(describe(&device.activeFormat()).size, into.size())
        };
        let unlock = || {
            if locked {
                device.unlockForConfiguration();
            }
        };

        let session = AVCaptureSession::new();
        let output = AVCaptureVideoDataOutput::new();
        let delegate = CameraOutput::new(into.clone());
        let queue = DispatchQueue::new("dev.yapp.camera.capture", None);
        session.beginConfiguration();
        let configured = (|| {
            if !session.canAddInput(&input) {
                return Err(CaptureError::Failed(IN_USE.into()));
            }
            session.addInput(&input);
            if !session.canAddOutput(&output) {
                return Err(CaptureError::Failed(
                    "the camera's pictures can't be had".into(),
                ));
            }
            session.addOutput(&output);
            let available: Vec<u32> = output
                .availableVideoCVPixelFormatTypes()
                .iter()
                .map(|n| n.as_u32())
                .collect();
            let pixels = pixel_format(&available).ok_or_else(|| {
                CaptureError::Failed("that camera's pictures can't be sent".into())
            })?;
            output.setVideoSettings(Some(&video_settings(pixels, delivered)));
            output.setAlwaysDiscardsLateVideoFrames(true);
            output.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            );
            Ok(())
        })();
        session.commitConfiguration();
        if let Err(e) = configured {
            unlock();
            return Err(e);
        }
        // From here its light is on.
        if !into.wanted() {
            unlock();
            return Err(CaptureError::Cancelled);
        }
        session.startRunning();
        unlock();
        let started = session.isRunning();
        let observers = if started {
            watch(&session, ours, into.clone())
        } else {
            Vec::new()
        };
        // Built either way: dropping it stops whatever did start.
        let running = Running {
            observers,
            stopping: Some(Stopping {
                session,
                _input: input,
                _output: output,
                _delegate: delegate,
                _hold: hold,
            }),
            queue,
            _awake: KeepAwake::new("A camera in a call"),
        };
        if !started {
            return Err(CaptureError::Failed(format!(
                "the camera didn't start ({IN_USE}?)"
            )));
        }
        // Unplugged before the watch began.
        if !device.isConnected() {
            into.ended(CaptureEnd::SourceClosed);
        }
        tracing::info!(
            width = delivered.width,
            height = delivered.height,
            locked,
            "camera capture started"
        );
        Ok(Capture::new(running))
    }
}

/// The output's settings: `pixels` at `size`.
///
/// # Safety
/// Reads Core Video's key constants.
unsafe fn video_settings(
    pixels: u32,
    size: FrameSize,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    // CFString and NSString are toll-free bridged: the same objects.
    let key = |k: &'static CFString| -> &'static NSString {
        // SAFETY: a CFString is an NSString.
        unsafe { &*(k as *const CFString).cast::<NSString>() }
    };
    let (format, width, height) = (
        NSNumber::new_u32(pixels),
        NSNumber::new_u32(size.width),
        NSNumber::new_u32(size.height),
    );
    // SAFETY: immutable framework constants.
    let keys = unsafe {
        [
            key(kCVPixelBufferPixelFormatTypeKey),
            key(kCVPixelBufferWidthKey),
            key(kCVPixelBufferHeightKey),
        ]
    };
    let values: [&AnyObject; 3] = [&format, &width, &height];
    NSDictionary::from_slices(&keys, &values)
}

/// Observe the camera going away and the session failing, ending `into` with why.
///
/// # Safety
/// `session` is a running capture session.
unsafe fn watch(
    session: &AVCaptureSession,
    ours: String,
    into: CameraIn,
) -> Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>> {
    let center = NSNotificationCenter::defaultCenter();
    let (gone_ours, gone_into) = (ours.clone(), into.clone());
    let gone = RcBlock::new(move |note: NonNull<NSNotification>| {
        // SAFETY: a notification valid for this call; its object is the device.
        let id = unsafe { note.as_ref() }
            .object()
            .and_then(|o| o.downcast::<AVCaptureDevice>().ok())
            // SAFETY: a device's id.
            .map(|d| unsafe { d.uniqueID() }.to_string());
        if let Some(why) = id.and_then(|id| heard(&gone_ours, Heard::Disconnected(id))) {
            tracing::info!("the camera was unplugged");
            gone_into.ended(why);
        }
    });
    let error = RcBlock::new(move |note: NonNull<NSNotification>| {
        // SAFETY: a notification valid for this call; AVFoundation puts the NSError
        // under its error key.
        let found = unsafe {
            note.as_ref()
                .userInfo()
                .and_then(|info| info.objectForKey(AVCaptureSessionErrorKey))
                .and_then(|e| e.downcast::<NSError>().ok())
        };
        let (code, said) =
            found.map_or((0, "the camera stopped".into()), |e| (e.code(), failed(&e)));
        tracing::info!(code, "the camera's session stopped on an error");
        if let Some(why) = heard(&ours, Heard::RuntimeError(code, said)) {
            into.ended(why);
        }
    });
    // SAFETY: observing two of AVFoundation's notifications with blocks that only read
    // them; the tokens are removed when the capture is dropped.
    unsafe {
        vec![
            center.addObserverForName_object_queue_usingBlock(
                Some(AVCaptureDeviceWasDisconnectedNotification),
                None,
                None,
                &gone,
            ),
            center.addObserverForName_object_queue_usingBlock(
                Some(AVCaptureSessionRuntimeErrorNotification),
                Some(session),
                None,
                &error,
            ),
        ]
    }
}

/// A camera capturing; stopped when dropped.
struct Running {
    observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    stopping: Option<Stopping>,
    queue: DispatchRetained<DispatchQueue>,
    _awake: KeepAwake,
}

/// What is let go of on the capture queue once the session has stopped.
struct Stopping {
    session: Retained<AVCaptureSession>,
    _input: Retained<AVCaptureDeviceInput>,
    _output: Retained<AVCaptureVideoDataOutput>,
    _delegate: Retained<CameraOutput>,
    /// The camera is closed once this goes.
    _hold: CameraHold,
}

// SAFETY: an AVCaptureSession is meant to be driven from a queue other than the main
// one, and is only touched here to start it (in `open`) and stop it (on our queue);
// the input and output are only kept alive; the delegate holds a `CameraIn`, which is
// `Send + Sync`.
unsafe impl Send for Stopping {}
// SAFETY: as `Stopping`; notification tokens and dispatch queues are thread safe.
unsafe impl Send for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        for observer in self.observers.drain(..) {
            // SAFETY: removing an observer this capture added.
            unsafe { center.removeObserver((*observer).as_ref()) };
        }
        if let Some(stopping) = self.stopping.take() {
            // `stopRunning` blocks until the camera is off: not on the caller's thread
            // (an async worker), on the capture queue, after the frames queued.
            self.queue.exec_async(move || {
                // SAFETY: stopping a session we started.
                unsafe { stopping.session.stopRunning() };
                drop(stopping);
            });
        }
    }
}

pub struct OutputIvars {
    into: CameraIn,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappCameraOutput"]
    #[ivars = OutputIvars]
    struct CameraOutput;

    unsafe impl NSObjectProtocol for CameraOutput {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for CameraOutput {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            // SAFETY: a sample buffer AVFoundation handed us, valid for this call.
            let Some(image) = (unsafe { sample.image_buffer() }) else {
                return;
            };
            // libwebrtc takes over one reference (it releases it when done).
            let raw = CFRetained::into_raw(image);
            // SAFETY: a valid CVPixelBuffer whose +1 reference we hand over.
            let buffer = unsafe { NativeBuffer::from_cv_pixel_buffer(raw.as_ptr().cast()) };
            self.ivars().into.frame(buffer);
        }
    }
);

impl CameraOutput {
    fn new(into: CameraIn) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputIvars { into });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_os_permission_is_read_as_granted_not_asked_or_denied() {
        assert_eq!(
            permission_from(AVAuthorizationStatus::Authorized),
            CameraPermission::Granted
        );
        assert_eq!(
            permission_from(AVAuthorizationStatus::NotDetermined),
            CameraPermission::NotAsked
        );
        for no in [
            AVAuthorizationStatus::Denied,
            AVAuthorizationStatus::Restricted,
        ] {
            assert_eq!(permission_from(no), CameraPermission::Denied);
        }
    }

    #[test]
    fn newer_device_types_are_listed_only_where_this_macos_has_them() {
        let on = |names: &'static [&'static str]| {
            move |name: &CStr| {
                let name = name.to_str().unwrap();
                names.iter().find(|n| **n == name).copied()
            }
        };
        assert_eq!(
            device_types(
                "built-in",
                on(&[
                    "AVCaptureDeviceTypeExternal",
                    "AVCaptureDeviceTypeExternalUnknown",
                    "AVCaptureDeviceTypeContinuityCamera"
                ])
            ),
            [
                "built-in",
                "AVCaptureDeviceTypeExternal",
                "AVCaptureDeviceTypeContinuityCamera"
            ],
            "macOS 14 and later"
        );
        assert_eq!(
            device_types("built-in", on(&["AVCaptureDeviceTypeExternalUnknown"])),
            ["built-in", "AVCaptureDeviceTypeExternalUnknown"],
            "before 14"
        );
        assert_eq!(device_types("built-in", on(&[])), ["built-in"]);
    }

    #[test]
    fn the_output_is_asked_for_nv12_and_a_camera_without_it_is_refused() {
        let yuy2 = u32::from_be_bytes(*b"yuvs");
        assert_eq!(
            pixel_format(&[yuy2, NV12_VIDEO_RANGE, NV12_FULL_RANGE]),
            Some(NV12_FULL_RANGE)
        );
        assert_eq!(
            pixel_format(&[yuy2, NV12_VIDEO_RANGE]),
            Some(NV12_VIDEO_RANGE)
        );
        assert_eq!(pixel_format(&[yuy2]), None);
        assert_eq!(pixel_format(&[]), Some(NV12_FULL_RANGE));
    }

    #[test]
    fn a_camera_in_use_gone_or_refused_fails_to_open_with_why() {
        let code = |e: AVError| e.0;
        assert_eq!(
            start_error(code(AVError::DeviceInUseByAnotherApplication), "x".into()),
            CaptureError::Failed(IN_USE.into())
        );
        assert_eq!(
            start_error(code(AVError::DeviceNotConnected), "x".into()),
            CaptureError::NotFound
        );
        assert_eq!(
            start_error(
                code(AVError::ApplicationIsNotAuthorizedToUseDevice),
                "x".into()
            ),
            CaptureError::NotPermitted
        );
        assert_eq!(
            start_error(-1, "it said this".into()),
            CaptureError::Failed("it said this".into())
        );
    }

    #[test]
    fn only_our_camera_unplugged_ends_it_and_session_errors_say_why() {
        assert_eq!(
            heard("ours", Heard::Disconnected("ours".into())),
            Some(CaptureEnd::SourceClosed)
        );
        assert_eq!(heard("ours", Heard::Disconnected("another".into())), None);
        assert_eq!(
            heard(
                "ours",
                Heard::RuntimeError(AVError::DeviceWasDisconnected.0, "x".into())
            ),
            Some(CaptureEnd::SourceClosed)
        );
        assert_eq!(
            heard(
                "ours",
                Heard::RuntimeError(AVError::DeviceInUseByAnotherApplication.0, "x".into())
            ),
            Some(CaptureEnd::Failed(IN_USE.into()))
        );
        assert_eq!(
            heard("ours", Heard::RuntimeError(-1, "it said this".into())),
            Some(CaptureEnd::Failed("it said this".into()))
        );
    }

    // The founder's, by hand: these use the real camera (its light comes on) and may
    // bring up the system's camera prompt. Never in CI or a default run:
    //   cargo test -p yapp-media-livekit --lib mac_camera -- --ignored --nocapture

    #[test]
    #[ignore = "reads the real cameras and permission: the founder runs it by hand"]
    fn by_hand_lists_the_cameras_and_the_permission() {
        let camera = MacCamera;
        println!("permission: {:?}", camera.permission());
        for c in camera.cameras().unwrap() {
            println!("camera: {c:?}");
        }
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    #[ignore = "opens the real camera (and may ask for it): the founder runs it by hand"]
    async fn by_hand_the_default_camera_sends_frames_then_unplug_it() {
        use std::sync::{Arc, Mutex};
        use std::time::Instant;

        use crate::camera::stage::Stage;
        use crate::capture::Preview;

        let (stage, _track) = Stage::new(
            crate::camera::Sending::of(Default::default()).size(),
            Preview::default(),
            crate::camera::effects::Effects::none(),
        );
        let ended = Arc::new(Mutex::new(Vec::new()));
        let heard_end = ended.clone();
        let into = stage.input(crate::camera::FPS, move |why| {
            heard_end.lock().unwrap().push(why)
        });
        let capture =
            tokio::task::spawn_blocking(move || MacCamera.start(None, into, CameraHold::new()))
                .await
                .unwrap()
                .expect("the default camera opens");
        println!("on: unplug the camera within 15 s to see it end (or wait)");
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until && ended.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("ended: {:?}", ended.lock().unwrap());
        drop(capture);
        println!("dropped: the camera's light goes out within a second");
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
