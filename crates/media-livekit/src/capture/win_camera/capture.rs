//! `WindowsCamera`: cameras listed, opened and read on a thread of their own.
//!
//! **Opening.** The camera is opened, its format set (720p30 or the nearest it lists,
//! [`choose`]) and its first picture read before [`WindowsCamera::start`] answers. Only
//! then is it known to work: Windows opens a camera another app has without complaint
//! and fails its first read. Pictures come as NV12 or YUY2 (Media Foundation's decoder
//! unpacks MJPG) and go out as I420.
//!
//! **Stopping.** The thread notices between two pictures, tens of milliseconds, and
//! shuts the camera down. A camera that has stopped sending keeps its thread waiting in
//! `ReadSample`, light on; after [`STOP_WAIT`] it is shut down under it, which ends the
//! wait.
//!
//! **Permission.** Windows has no prompt for desktop apps, only a switch for all of
//! them, and no documented way for one to read it (`AppCapability` is for packaged
//! apps). So [`WindowsCamera::permission`] can't see it: opening the camera is refused,
//! which is [`CaptureError::NotPermitted`].
#![allow(unsafe_code)] // Media Foundation; each block says why it is sound.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use livekit::webrtc::prelude::I420Buffer;
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer2, IMFMediaBuffer, IMFMediaSource, IMFMediaType, IMFSample, IMFSourceReader,
    IMFSourceReaderEx, MF_E_NO_MORE_TYPES, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MF2DBuffer_LockFlags_Read, MFMediaType_Video, MFVideoFormat_MJPG,
    MFVideoFormat_NV12, MFVideoFormat_YUY2,
};
use windows::core::Interface;
use yapp_client_core::call::CameraHold;

use super::choices::{
    NativeFormat, Packing, choose, end_reason, frames_a_second, start_error, unpacked,
};
use super::media_foundation::MediaFoundation;
use super::pictures::{Layout, Pixels, aperture, to_i420};
use crate::capture::camera::{CameraIn, CameraInfo, CameraPermission, CameraSource, listed};
use crate::capture::{Capture, CaptureError, FrameSize, NoAnswer, answer_unless_called_off};

/// The camera's pictures, among the streams it may have (stills, sound).
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
/// How long a camera may take to open and send its first picture.
const START_WAIT: Duration = Duration::from_secs(10);
/// How long a camera told to stop may take to send its last picture; one in the dark
/// sends five or so a second.
const STOP_WAIT: Duration = Duration::from_millis(500);
/// More formats than any camera lists: a driver that never says it's done ends here.
const MOST_FORMATS: u32 = 4096;

/// This PC's cameras.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsCamera;

impl CameraSource for WindowsCamera {
    /// Windows has no default camera; the first listed counts as it.
    fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
        let found = MediaFoundation::start()?
            .cameras()
            .map_err(|e| CaptureError::Failed(format!("couldn't list the cameras: {e}")))?;
        let named = found.iter().filter_map(|camera| {
            let id = camera.id()?;
            let name = camera.name().unwrap_or_else(|| "Camera".into());
            Some((id, name))
        });
        Ok(listed(named, None))
    }

    /// Always granted, as nothing here is asked of the person; whether the switch in
    /// Windows' settings is off shows when the camera is opened (see the top).
    fn permission(&self) -> CameraPermission {
        CameraPermission::Granted
    }

    fn start(
        &self,
        camera: Option<&str>,
        into: CameraIn,
        hold: CameraHold,
    ) -> Result<Capture, CaptureError> {
        let (camera, stop, device) = (
            camera.map(str::to_owned),
            Arc::new(AtomicBool::new(false)),
            OpenDevice::default(),
        );
        let (ready, started) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let (until, opened, input) = (stop.clone(), device.clone(), into.clone());
        std::thread::Builder::new()
            .name("yapp-camera".into())
            .spawn(move || {
                // These go last: whoever waits on them knows the camera is off.
                let _done: (mpsc::Sender<()>, CameraHold) = (done, hold);
                run(camera.as_deref(), &input, &until, &opened, &ready);
            })
            .map_err(|e| CaptureError::Failed(format!("couldn't start the camera: {e}")))?;
        // Dropped on the way out if it doesn't start, which stops whatever did.
        let running = Running {
            stop,
            device,
            finished: Some(finished),
        };
        match answer_unless_called_off(&started, &|| into.wanted(), START_WAIT) {
            Ok(started) => started.map(|()| Capture::new(running)),
            Err(NoAnswer::CalledOff) => Err(CaptureError::Cancelled),
            Err(NoAnswer::TimedOut) => Err(CaptureError::Failed(
                "the camera didn't start: no picture came from it".into(),
            )),
        }
    }
}

/// The camera while it is open, to shut down from another thread than the one reading.
#[derive(Clone, Default)]
struct OpenDevice(Arc<Mutex<Option<Source>>>);

struct Source(IMFMediaSource);

// SAFETY: Media Foundation's objects are free-threaded: they may be called from any
// thread, without marshalling.
unsafe impl Send for Source {}

impl OpenDevice {
    fn hold(&self, source: IMFMediaSource) {
        *self.lock() = Some(Source(source));
    }

    /// Turn the camera off, if it is on. Returns once it is, also when another thread
    /// is the one doing it.
    fn shut_down(&self) {
        let mut held = self.lock();
        if let Some(Source(source)) = held.take() {
            // SAFETY: a valid source; shutting one down again only returns an error.
            if let Err(e) = unsafe { source.Shutdown() } {
                tracing::debug!(error = %e, "shutting the camera down");
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Source>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// A camera capturing; stopped when dropped.
struct Running {
    stop: Arc<AtomicBool>,
    device: OpenDevice,
    /// Hears (by hanging up) that the camera's thread is done.
    finished: Option<mpsc::Receiver<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let (Some(finished), device) = (self.finished.take(), self.device.clone()) else {
            return;
        };
        // Not on the caller's thread (an async worker): this waits. Detached: it ends by
        // itself, right after the camera.
        let watching = std::thread::Builder::new()
            .name("yapp-camera-off".into())
            .spawn(move || {
                if finished.recv_timeout(STOP_WAIT) == Err(mpsc::RecvTimeoutError::Timeout) {
                    tracing::info!("the camera stopped answering: shutting it down");
                    device.shut_down();
                }
            });
        if let Err(e) = watching {
            tracing::warn!(error = %e, "nothing watches that the camera goes off");
        }
    }
}

/// Why reading a camera stopped: Windows' error code (0 where it gave none) and words.
struct Stopped {
    code: i32,
    said: String,
}

impl From<windows::core::Error> for Stopped {
    fn from(e: windows::core::Error) -> Self {
        Stopped {
            code: e.code().0,
            said: e.message(),
        }
    }
}

/// The camera's thread: open `camera` (`None`: the first), answer on `ready` once its
/// first picture is in, and send its pictures `into` the stage until told to `stop`.
fn run(
    camera: Option<&str>,
    into: &CameraIn,
    stop: &AtomicBool,
    device: &OpenDevice,
    ready: &mpsc::Sender<Result<(), CaptureError>>,
) {
    let windows = match MediaFoundation::start() {
        Ok(windows) => windows,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let (id, reader) = match open(&windows, camera, into, stop, device) {
        Ok(opened) => opened,
        Err(e) => {
            device.shut_down();
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut on = false;
    let stopped = read(reader, into, stop, || {
        on = true;
        let _ = ready.send(Ok(()));
    });
    // The light goes off before anyone hears about it.
    device.shut_down();
    let Err(Stopped { code, said }) = stopped else {
        return;
    };
    tracing::info!(code = format!("{code:#010X}"), said, "the camera stopped");
    if on {
        into.ended(end_reason(code, &said, is_listed(&windows, &id)));
    } else {
        let _ = ready.send(Err(start_error(code, &said)));
    }
}

/// Whether Windows still lists the camera `id`; yes if it can't say.
fn is_listed(windows: &MediaFoundation, id: &str) -> bool {
    windows
        .cameras()
        .map(|now| now.iter().any(|camera| camera.id().as_deref() == Some(id)))
        .unwrap_or(true)
}

/// Open `camera` and set it to about the size and rate asked `into`. Gives its id and what
/// reads it. Any step may take a camera seconds: once called off it goes no further.
fn open(
    windows: &MediaFoundation,
    camera: Option<&str>,
    into: &CameraIn,
    stop: &AtomicBool,
    device: &OpenDevice,
) -> Result<(String, Reader), CaptureError> {
    let still_wanted = || match into.wanted() && !stop.load(Ordering::SeqCst) {
        true => Ok(()),
        false => Err(CaptureError::Cancelled),
    };
    let why = |e: windows::core::Error| start_error(e.code().0, &e.message());
    let found = windows
        .cameras()
        .map_err(why)?
        .into_iter()
        .filter_map(|c| c.id().map(|id| (id, c)))
        .find(|(id, _)| camera.is_none_or(|wanted| wanted == id));
    let (id, found) = found.ok_or(CaptureError::NotFound)?;
    still_wanted()?;
    let source = found.open().map_err(why)?;
    device.hold(source.clone());
    still_wanted()?;
    let reader = windows.reader(&source).map_err(why)?;
    still_wanted()?;
    let native = native_types(&reader).map_err(why)?;
    let formats: Vec<_> = native.iter().map(native_format).collect();
    let chosen = choose(&formats, into.size(), into.fps())
        .and_then(|i| Some((native.get(i)?, formats.get(i).copied().flatten()?)));
    let Some((native, format)) = chosen else {
        return Err(CaptureError::Failed(
            "that camera doesn't list any picture YAPP can send".into(),
        ));
    };
    still_wanted()?;
    set_format(windows, &reader, native, format.packing).map_err(why)?;
    still_wanted()?;
    let layout = layout(&reader)
        .map_err(why)?
        .ok_or_else(|| CaptureError::Failed("that camera's pictures can't be read".into()))?;
    tracing::info!(
        packing = ?format.packing,
        rate = format.rate,
        width = layout.visible.width,
        height = layout.visible.height,
        "camera opened"
    );
    Ok((id, Reader { reader, layout }))
}

/// The formats the camera lists, in its order.
fn native_types(reader: &IMFSourceReader) -> windows::core::Result<Vec<IMFMediaType>> {
    let mut types = Vec::new();
    for i in 0..MOST_FORMATS {
        // SAFETY: a valid reader; past the last format it returns an error.
        match unsafe { reader.GetNativeMediaType(VIDEO, i) } {
            Ok(native) => types.push(native),
            Err(e) if e.code() == MF_E_NO_MORE_TYPES => break,
            Err(e) => return Err(e),
        }
    }
    Ok(types)
}

/// What one of the camera's formats offers, if we can use it.
fn native_format(native: &IMFMediaType) -> Option<NativeFormat> {
    // SAFETY: reading attributes of a valid media type.
    unsafe {
        let subtype = native.GetGUID(&MF_MT_SUBTYPE).ok()?;
        let packing = [
            (MFVideoFormat_NV12, Packing::Nv12),
            (MFVideoFormat_YUY2, Packing::Yuy2),
            (MFVideoFormat_MJPG, Packing::Mjpg),
        ]
        .into_iter()
        .find_map(|(guid, packing)| (guid == subtype).then_some(packing))?;
        let (width, height) = unpacked(native.GetUINT64(&MF_MT_FRAME_SIZE).ok()?);
        Some(NativeFormat {
            packing,
            size: FrameSize { width, height },
            rate: frames_a_second(native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0)),
        })
    }
}

/// Set the camera to `native`, and the reader to hand its pictures over uncompressed.
fn set_format(
    windows: &MediaFoundation,
    reader: &IMFSourceReader,
    native: &IMFMediaType,
    packing: Packing,
) -> windows::core::Result<()> {
    // SAFETY: a valid reader, one of its own native formats, and media types of ours
    // that are filled in before they are used.
    unsafe {
        // Only the pictures: a stream left on would have to be read too.
        reader.SetStreamSelection(ALL, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        // Set by name: left to itself, the reader picks whichever native format it
        // likes for the output asked of it.
        reader
            .cast::<IMFSourceReaderEx>()?
            .SetNativeMediaType(VIDEO, native)?;
        if packing != Packing::Mjpg {
            return reader.SetCurrentMediaType(VIDEO, None, native);
        }
        // The reader finds a decoder for it. Not every one gives NV12.
        let mut set = Ok(());
        for subtype in [MFVideoFormat_NV12, MFVideoFormat_YUY2] {
            let decoded = windows.media_type()?;
            decoded.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            decoded.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            set = reader.SetCurrentMediaType(VIDEO, None, &decoded);
            if set.is_ok() {
                break;
            }
        }
        set
    }
}

/// How the pictures the reader hands over now are laid out; `None` for a kind we
/// didn't ask for.
fn layout(reader: &IMFSourceReader) -> windows::core::Result<Option<Layout>> {
    // SAFETY: a valid reader.
    let current = unsafe { reader.GetCurrentMediaType(VIDEO) }?;
    layout_of(&current)
}

fn layout_of(current: &IMFMediaType) -> windows::core::Result<Option<Layout>> {
    // SAFETY: reading attributes of a valid media type, the blob into a buffer whose
    // length goes with it.
    unsafe {
        let subtype = current.GetGUID(&MF_MT_SUBTYPE)?;
        let pixels = if subtype == MFVideoFormat_NV12 {
            Pixels::Nv12
        } else if subtype == MFVideoFormat_YUY2 {
            Pixels::Yuy2
        } else {
            return Ok(None);
        };
        let (width, height) = unpacked(current.GetUINT64(&MF_MT_FRAME_SIZE)?);
        let mut area = [0; 16];
        let shown = current
            .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None)
            .ok()
            .and_then(|()| aperture(&area));
        // Stored as an unsigned number, meant as a signed one.
        let stride = current.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok();
        Ok(Some(Layout::new(
            pixels,
            FrameSize { width, height },
            shown,
            stride.map(|s| s as i32),
        )))
    }
}

/// An open camera's pictures.
struct Reader {
    reader: IMFSourceReader,
    layout: Layout,
}

/// Send the camera's pictures `into` the stage until told to `stop` (`Ok`) or it stops
/// by itself; `first` is called once the first is on its way.
fn read(
    mut reader: Reader,
    into: &CameraIn,
    stop: &AtomicBool,
    first: impl FnOnce(),
) -> Result<(), Stopped> {
    let stopping = || stop.load(Ordering::SeqCst);
    let mut first = Some(first);
    while !stopping() {
        let next = reader.next(into.size());
        // Also where the read failed: a camera shut down under it fails it.
        if stopping() {
            break;
        }
        let Some(picture) = next? else {
            continue;
        };
        into.frame(picture);
        if let Some(first) = first.take() {
            first();
        }
    }
    Ok(())
}

impl Reader {
    /// Wait for the next picture. `None` where the camera skipped one, or sent one that
    /// is cut short (a USB hiccup).
    fn next(&mut self, max: FrameSize) -> Result<Option<I420Buffer>, Stopped> {
        let (mut flags, mut sample) = (0, None);
        // SAFETY: a valid reader in its blocking mode, and somewhere to put the answers.
        unsafe {
            self.reader
                .ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))
        }?;
        let said = |flag: i32| flags & flag as u32 != 0;
        if said(MF_SOURCE_READERF_ERROR.0) || said(MF_SOURCE_READERF_ENDOFSTREAM.0) {
            return Err(Stopped {
                code: 0,
                said: "the camera stopped sending pictures".into(),
            });
        }
        if said(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) {
            self.layout = layout(&self.reader)?.ok_or_else(|| Stopped {
                code: 0,
                said: "the camera changed to pictures YAPP can't read".into(),
            })?;
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        let picture = picture(&sample, &self.layout, max)?;
        if picture.is_none() {
            tracing::debug!("a picture from the camera was cut short");
        }
        Ok(picture)
    }
}

/// The picture in `sample`, ready to send.
fn picture(
    sample: &IMFSample,
    layout: &Layout,
    max: FrameSize,
) -> windows::core::Result<Option<I420Buffer>> {
    // SAFETY: a valid sample; one with a single buffer gives that buffer, no copy.
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
    picture_in(&buffer, layout, max)
}

fn picture_in(
    buffer: &IMFMediaBuffer,
    layout: &Layout,
    max: FrameSize,
) -> windows::core::Result<Option<I420Buffer>> {
    // One that knows its own lines says how far apart they are, padding and all.
    if let Ok(lines) = buffer.cast::<IMF2DBuffer2>() {
        let (mut top, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
        let (mut stride, mut length) = (0, 0);
        // SAFETY: locked for reading until `Unlock2D`; `length` bytes from `start` are
        // readable, and the first line begins `top - start` bytes into them.
        unsafe {
            lines.Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &mut top,
                &mut stride,
                &mut start,
                &mut length,
            )?;
            let skipped = (top as usize).checked_sub(start as usize);
            let picture = match (skipped, usize::try_from(stride)) {
                (Some(skipped), Ok(stride)) if !start.is_null() => {
                    std::slice::from_raw_parts(start.cast_const(), length as usize)
                        .get(skipped..)
                        .and_then(|bytes| to_i420(bytes, layout, stride, max))
                }
                // Upside down: no camera's NV12 or YUY2 is.
                _ => None,
            };
            lines.Unlock2D()?;
            return Ok(picture);
        }
    }
    let (mut start, mut length) = (std::ptr::null_mut(), 0);
    // SAFETY: locked until `Unlock`, with `length` readable bytes from `start`.
    unsafe {
        buffer.Lock(&mut start, None, Some(&mut length))?;
        let picture = if start.is_null() {
            None
        } else {
            let bytes = std::slice::from_raw_parts(start.cast_const(), length as usize);
            to_i420(bytes, layout, layout.stride, max)
        };
        buffer.Unlock()?;
        Ok(picture)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Media::MediaFoundation::MFVideoFormat_H264;
    use windows::core::{HRESULT, s, w};

    use super::super::media_foundation::{created, function, library};
    use super::*;

    // None of these lists or opens a camera: they check that our reading of Media
    // Foundation's own objects is right, on a machine without one.

    fn video(subtype: &windows::core::GUID, width: u64, height: u64) -> IMFMediaType {
        let windows = MediaFoundation::start().expect("Media Foundation is installed");
        let made = windows.media_type().unwrap();
        // SAFETY: filling in a valid media type.
        unsafe {
            made.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
            made.SetGUID(&MF_MT_SUBTYPE, subtype).unwrap();
            made.SetUINT64(&MF_MT_FRAME_SIZE, (width << 32) | height)
                .unwrap();
            made.SetUINT64(&MF_MT_FRAME_RATE, (30 << 32) | 1).unwrap();
        }
        made
    }

    const HD: FrameSize = FrameSize {
        width: 1280,
        height: 720,
    };

    #[test]
    fn a_native_format_is_read_from_its_media_type() {
        for (subtype, packing) in [
            (MFVideoFormat_NV12, Packing::Nv12),
            (MFVideoFormat_YUY2, Packing::Yuy2),
            (MFVideoFormat_MJPG, Packing::Mjpg),
        ] {
            assert_eq!(
                native_format(&video(&subtype, 1280, 720)),
                Some(NativeFormat {
                    packing,
                    size: HD,
                    rate: 30.0
                })
            );
        }
        assert_eq!(native_format(&video(&MFVideoFormat_H264, 1280, 720)), None);
    }

    #[test]
    fn a_padded_pictures_layout_is_read_from_its_media_type() {
        let padded = video(&MFVideoFormat_NV12, 1920, 1088);
        let mut area = [0; 16];
        area[8..12].copy_from_slice(&1920_i32.to_le_bytes());
        area[12..].copy_from_slice(&1080_i32.to_le_bytes());
        // SAFETY: filling in a valid media type.
        unsafe {
            padded
                .SetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &area)
                .unwrap();
            padded.SetUINT32(&MF_MT_DEFAULT_STRIDE, 2048).unwrap();
        }
        let layout = layout_of(&padded).unwrap().unwrap();
        assert_eq!((layout.stored.height, layout.visible.height), (1088, 1080));
        assert_eq!(layout.stride, 2048);
        let compressed = video(&MFVideoFormat_MJPG, 1280, 720);
        assert_eq!(layout_of(&compressed).unwrap(), None);
    }

    /// A buffer as cameras and decoders send them: one that knows its own lines, and a
    /// plain one.
    #[test]
    fn a_picture_is_read_from_either_kind_of_media_foundation_buffer() {
        type Create2d = unsafe extern "system" fn(u32, u32, u32, i32, *mut *mut c_void) -> HRESULT;
        type CreatePlain = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
        let _windows = MediaFoundation::start().expect("Media Foundation is installed");
        let platform = library(w!("mfplat.dll")).unwrap();
        // SAFETY: the signatures Microsoft documents for these names; each buffer is
        // written only while locked, within the size it was made with.
        let (lines, plain): (IMFMediaBuffer, IMFMediaBuffer) = unsafe {
            let create: Create2d = function(platform, s!("MFCreate2DMediaBuffer")).unwrap();
            let nv12 = u32::from_le_bytes(*b"NV12");
            let lines: IMFMediaBuffer = created(|out| create(66, 4, nv12, 0, out)).unwrap();
            let create: CreatePlain = function(platform, s!("MFCreateMemoryBuffer")).unwrap();
            let plain: IMFMediaBuffer = created(|out| create(66 * 6, out)).unwrap();
            (lines, plain)
        };
        // Line n of brightness is all n + 1; colour is all 90 and 200.
        let mut packed: Vec<u8> = (1..=4).flat_map(|n| [n; 66]).collect();
        packed.extend([90, 200].repeat(66));
        // SAFETY: as above.
        unsafe {
            let two_d: IMF2DBuffer2 = lines.cast().unwrap();
            two_d.ContiguousCopyFrom(&packed).unwrap();
            let mut start = std::ptr::null_mut();
            plain.Lock(&mut start, None, None).unwrap();
            std::ptr::copy_nonoverlapping(packed.as_ptr(), start, packed.len());
            plain.Unlock().unwrap();
            plain.SetCurrentLength(packed.len() as u32).unwrap();
        }
        let size = FrameSize {
            width: 66,
            height: 4,
        };
        let layout = Layout::new(Pixels::Nv12, size, None, None);
        for buffer in [&lines, &plain] {
            let picture = picture_in(buffer, &layout, HD).unwrap().unwrap();
            let (stride, _, _) = picture.strides();
            let (y, u, v) = picture.data();
            for (n, line) in y.chunks(stride as usize).enumerate() {
                assert!(line[..66].iter().all(|&b| b as usize == n + 1), "line {n}");
            }
            assert!(u.iter().all(|&b| b == 90) && v.iter().all(|&b| b == 200));
        }
    }

    // By hand, on a Windows PC with a camera: these use the real one (its light comes
    // on). Never in CI or a default run:
    //   cargo test -p yapp-media-livekit --lib win_camera -- --ignored --nocapture --test-threads=1

    #[test]
    #[ignore = "lists the real cameras: run it by hand"]
    fn by_hand_lists_the_cameras() {
        for c in WindowsCamera.cameras().unwrap() {
            println!("camera: {c:?}");
        }
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    #[ignore = "opens the real camera: run it by hand"]
    async fn by_hand_the_first_camera_sends_pictures_then_unplug_it() {
        use std::time::Instant;

        use crate::camera::effects::Effects;
        use crate::camera::stage::Stage;
        use crate::capture::Preview;

        let (stage, _track) = Stage::new(HD, Preview::default(), Effects::none());
        let ended = Arc::new(Mutex::new(Vec::new()));
        let heard_end = ended.clone();
        let into = stage.input(crate::camera::FPS, move |why| {
            heard_end.lock().unwrap().push(why)
        });
        let asked = Instant::now();
        let opened =
            tokio::task::spawn_blocking(move || WindowsCamera.start(None, into, CameraHold::new()))
                .await
                .unwrap();
        let capture = match opened {
            Ok(capture) => capture,
            // What to see with the privacy switch off, or the camera open elsewhere.
            Err(e) => {
                println!("didn't open: {e:?}");
                return;
            }
        };
        println!(
            "on after {:?}: unplug it within 15 s, or wait",
            asked.elapsed()
        );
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
