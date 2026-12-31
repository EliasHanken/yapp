//! Apple's own person outline, for every picture: Vision's
//! `VNGeneratePersonSegmentationRequest` at its middle level, which gives 512×384 and works
//! mostly on the Mac's chip for AI. It comes with macOS 12. All of it happens on this Mac,
//! and nothing is kept (docs/research/camera-edges.md, "Apple's outline").
//!
//! Vision is opened when an effect first needs it, and its classes are asked for by name: the
//! app starts on macOS 11, which lacks this one and stays with our model.
#![allow(unsafe_code)] // Objective-C and Core Video; each block says why it is sound.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::time::Duration;

use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{ClassType, msg_send};
use objc2_core_foundation::{CFDictionary, CFRetained};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferIOSurfacePropertiesKey, kCVReturnSuccess,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSString};

use super::frame::I420;
use super::ladder::FRESH;
use super::masks::{MakeSegmenter, Of, Outline, Segmenter};

/// `'420f'`: what the camera is asked for.
const NV12: u32 = u32::from_be_bytes(*b"420f");
/// `'L008'`: a byte a pixel.
const GREY: u32 = u32::from_be_bytes(*b"L008");
/// `VNGeneratePersonSegmentationRequestQualityLevelBalanced`.
const BALANCED: usize = 1;
/// Pictures handed over in turns, so none is written while Vision may still look at it.
const PICTURES: usize = 3;

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn pthread_set_qos_class_self_np(class: u32, within: i32) -> i32;
}
/// Work someone is waiting for. Vision hands it on to the threads it works on.
const USER_INITIATED: u32 = 0x19;
const RTLD_LAZY: i32 = 1;
const VISION: &CStr = c"/System/Library/Frameworks/Vision.framework/Vision";

/// Apple's outline, if this macOS has it. Asks nothing of Vision yet.
pub(crate) fn outline() -> Option<MakeSegmenter> {
    objc2::available!(macos = 12.0)
        .then(|| Arc::new(|| Ok(Box::new(Apple::new()?) as Box<dyn Segmenter>)) as MakeSegmenter)
}

pub(crate) struct Apple {
    /// The request and what it remembers of the frames before, by which Vision keeps the
    /// outline steady; made anew where those are of no use.
    asking: Option<Asking>,
    /// The frame last looked at.
    last: Option<Of>,
    pictures: Vec<CFRetained<CVPixelBuffer>>,
    size: (usize, usize),
    turn: usize,
}

struct Asking {
    request: Retained<AnyObject>,
    handler: Retained<AnyObject>,
}

// SAFETY: a request, its handler and the pictures are used by one thread at a time (they
// are only reached through `&mut Apple`), and none of them is tied to the one that made it.
unsafe impl Send for Apple {}

impl Apple {
    /// On the thread it will work on.
    pub(crate) fn new() -> Result<Self, String> {
        // A picture waits for it. At the ordinary class other programs' work got between its
        // steps: 15 in 100 outlines took over 22 ms on a busy Mac, not 2 in 100.
        // SAFETY: changes this thread's own class to one the system knows.
        unsafe { pthread_set_qos_class_self_np(USER_INITIATED, 0) };
        // SAFETY: a system framework's own path; loading it again only counts it.
        if unsafe { dlopen(VISION.as_ptr(), RTLD_LAZY) }.is_null() {
            return Err("Vision didn't load".into());
        }
        Ok(Apple {
            asking: Some(Asking::new()?),
            last: None,
            pictures: Vec::new(),
            size: (0, 0),
            turn: 0,
        })
    }

    /// What asks about the frame `of`. What Vision remembers from another framing, or from
    /// before a pause, is somewhere else: then it starts anew.
    fn asking(&mut self, of: Of) -> Result<&Asking, String> {
        let goes_on = |last: Of| {
            last.framing == of.framing && of.at.saturating_duration_since(last.at) <= FRESH
        };
        if !self.last.is_some_and(goes_on) {
            self.asking = None;
        }
        self.last = Some(of);
        match &mut self.asking {
            Some(asking) => Ok(asking),
            none => Ok(none.insert(Asking::new()?)),
        }
    }

    /// `frame` as Vision takes it.
    fn picture(&mut self, frame: &I420) -> Result<CFRetained<CVPixelBuffer>, String> {
        if self.size != (frame.width, frame.height) {
            self.pictures.clear();
            for _ in 0..PICTURES {
                self.pictures.push(new_picture(frame.width, frame.height)?);
            }
            self.size = (frame.width, frame.height);
        }
        self.turn = (self.turn + 1) % PICTURES;
        let picture = self.pictures[self.turn].clone();
        fill(&picture, frame)?;
        Ok(picture)
    }
}

impl Segmenter for Apple {
    fn segment(&mut self, frame: &I420, of: Of) -> Result<Outline, String> {
        let picture = self.picture(frame)?;
        autoreleasepool(|_| self.asking(of)?.about(&picture))
    }
}

fn class(name: &CStr) -> Result<&'static AnyClass, String> {
    AnyClass::get(name).ok_or_else(|| format!("this macOS has no {}", name.to_string_lossy()))
}

impl Asking {
    fn new() -> Result<Self, String> {
        let request = class(c"VNGeneratePersonSegmentationRequest")?;
        let handler = class(c"VNSequenceRequestHandler")?;
        // SAFETY: both have a plain `init`; the two properties take an unsigned integer and
        // an OSType, and get values Apple lists for them.
        unsafe {
            let request: Allocated<AnyObject> = msg_send![request, alloc];
            let request: Retained<AnyObject> = msg_send![request, init];
            let () = msg_send![&*request, setQualityLevel: BALANCED];
            let () = msg_send![&*request, setOutputPixelFormat: GREY];
            let handler: Allocated<AnyObject> = msg_send![handler, alloc];
            let handler: Retained<AnyObject> = msg_send![handler, init];
            Ok(Asking { request, handler })
        }
    }

    fn about(&self, picture: &CVPixelBuffer) -> Result<Outline, String> {
        let requests = NSArray::from_slice(&[&*self.request]);
        let mut error: *mut NSError = ptr::null_mut();
        // SAFETY: an array of one request, a live picture and a place for an error, as the
        // method asks; it returns when the request is done.
        let done: Bool = unsafe {
            msg_send![&*self.handler, performRequests: &*requests, onCVPixelBuffer: picture,
                error: &mut error]
        };
        if !done.as_bool() {
            // SAFETY: null, or an error that lives until the pool around this is drained.
            let said = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
            return Err(said.unwrap_or_else(|| "Vision said no".into()));
        }
        // SAFETY: a request's results are nil or an array; ours holds observations with a
        // `pixelBuffer`, alive as long as they are. Whether it answers is asked first.
        unsafe {
            let results: Option<Retained<NSArray<AnyObject>>> = msg_send![&*self.request, results];
            let first = results.as_ref().and_then(|found| found.firstObject());
            let first = first.ok_or("no outline came")?;
            let has: Bool = msg_send![&*first, respondsToSelector: objc2::sel!(pixelBuffer)];
            if !has.as_bool() {
                return Err("something else than an outline came".into());
            }
            let mask: *mut CVPixelBuffer = msg_send![&*first, pixelBuffer];
            read(mask.as_ref().ok_or("an empty outline came")?)
        }
    }
}

fn new_picture(w: usize, h: usize) -> Result<CFRetained<CVPixelBuffer>, String> {
    let shared = NSDictionary::<NSString, AnyObject>::new();
    // SAFETY: an immutable constant of Core Video's; a CFString is an NSString.
    let key = unsafe { &*ptr::from_ref(kCVPixelBufferIOSurfacePropertiesKey).cast::<NSString>() };
    let shared: &AnyObject = shared.as_super().as_super();
    let how = NSDictionary::from_slices(&[key], &[shared]);
    let mut made: *mut CVPixelBuffer = ptr::null_mut();
    // SAFETY: a size, a format Core Video knows, a dictionary of its own keys (a CFDictionary
    // is an NSDictionary) and a place for the result, which is ours to release.
    unsafe {
        let how = &*Retained::as_ptr(&how).cast::<CFDictionary>();
        let said = CVPixelBufferCreate(None, w, h, NV12, Some(how), NonNull::from(&mut made));
        match NonNull::new(made) {
            Some(made) if said == kCVReturnSuccess => Ok(CFRetained::from_raw(made)),
            _ => Err(format!("no picture for Vision ({said})")),
        }
    }
}

/// `work` with `buffer`'s bytes held in place.
fn with_bytes<T>(
    buffer: &CVPixelBuffer,
    how: CVPixelBufferLockFlags,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    // SAFETY: locked before its bytes are touched and unlocked the same way after.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, how) } != kCVReturnSuccess {
        return Err("a picture can't be read".into());
    }
    let done = work();
    // SAFETY: as above.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, how) };
    done
}

/// Puts `frame` into `picture`, which is of its size.
fn fill(picture: &CVPixelBuffer, frame: &I420) -> Result<(), String> {
    let (w, h) = (frame.width, frame.height);
    with_bytes(picture, CVPixelBufferLockFlags(0), || {
        let row = |plane: usize, y: usize| {
            let base = CVPixelBufferGetBaseAddressOfPlane(picture, plane).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRowOfPlane(picture, plane);
            if base.is_null() || stride < w {
                return Err("a picture without its planes");
            }
            // SAFETY: made by `new_picture` as NV12 of `w`×`h`: `h` rows of light and half
            // as many of colour, each `stride` bytes apart and `w` long; locked, and written
            // by nobody else.
            Ok(unsafe { std::slice::from_raw_parts_mut(base.add(y * stride), w) })
        };
        for (y, light) in frame.y.chunks_exact(w).enumerate() {
            row(0, y)?.copy_from_slice(light);
        }
        for y in 0..h / 2 {
            let along = y * (w / 2)..(y + 1) * (w / 2);
            let colours = frame.u[along.clone()].iter().zip(&frame.v[along]);
            for (out, (&u, &v)) in row(1, y)?.as_chunks_mut::<2>().0.iter_mut().zip(colours) {
                *out = [u, v];
            }
        }
        Ok(())
    })
}

/// The outline in `mask`, a byte a pixel.
fn read(mask: &CVPixelBuffer) -> Result<Outline, String> {
    let (w, h) = (CVPixelBufferGetWidth(mask), CVPixelBufferGetHeight(mask));
    if CVPixelBufferGetPixelFormatType(mask) != GREY || w < 2 || h < 2 {
        return Err(format!("an outline of another kind came, {w}×{h}"));
    }
    with_bytes(mask, CVPixelBufferLockFlags::ReadOnly, || {
        let base = CVPixelBufferGetBaseAddress(mask).cast::<u8>();
        let stride = CVPixelBufferGetBytesPerRow(mask);
        if base.is_null() || stride < w {
            return Err("an outline without its bytes".into());
        }
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            // SAFETY: `h` rows of `w` bytes, `stride` apart, locked for reading.
            pixels
                .extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(y * stride), w) });
        }
        Ok(Outline::new(w, h, pixels))
    })
}

unsafe extern "C" {
    fn clock_gettime_nsec_np(clock: u32) -> u64;
}

/// How long this Mac has slept since it was started: `Instant` stands still meanwhile, so an
/// outline from before would pass for a fresh one.
pub(crate) fn asleep() -> Duration {
    const MONOTONIC_RAW: u32 = 4;
    const UPTIME_RAW: u32 = 8;
    // SAFETY: reads two of the system's clocks: one that goes on in sleep, one that doesn't.
    let (all, awake) = unsafe {
        (
            clock_gettime_nsec_np(MONOTONIC_RAW),
            clock_gettime_nsec_np(UPTIME_RAW),
        )
    };
    Duration::from_nanos(all.saturating_sub(awake))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use objc2_core_video::{
        CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidthOfPlane,
    };

    use super::*;

    /// Every pixel where it belongs, the colours in the order NV12 has them.
    #[test]
    fn a_frame_gets_to_vision_as_it_is() {
        let mut frame = I420::new(328, 184);
        frame.fill_pattern(3);
        let picture = new_picture(328, 184).unwrap();
        fill(&picture, &frame).unwrap();
        assert_eq!(CVPixelBufferGetPlaneCount(&picture), 2);
        let plane = |plane: usize, wide: usize| -> Vec<u8> {
            assert_eq!(CVPixelBufferGetWidthOfPlane(&picture, plane) * wide, 328);
            let base = CVPixelBufferGetBaseAddressOfPlane(&picture, plane).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRowOfPlane(&picture, plane);
            (0..CVPixelBufferGetHeightOfPlane(&picture, plane))
                // SAFETY: rows of 328 bytes, `stride` apart, locked for reading.
                .flat_map(|y| unsafe { std::slice::from_raw_parts(base.add(y * stride), 328) })
                .copied()
                .collect()
        };
        with_bytes(&picture, CVPixelBufferLockFlags::ReadOnly, || {
            assert_eq!(plane(0, 1), frame.y);
            let colours: Vec<u8> = frame
                .u
                .iter()
                .zip(&frame.v)
                .flat_map(|(&u, &v)| [u, v])
                .collect();
            assert_eq!(plane(1, 2), colours);
            Ok(())
        })
        .unwrap();
        assert!(read(&picture).is_err(), "a picture is no outline");
    }

    /// Vision steadies an outline by those before: not by one of another framing, or of a
    /// while ago.
    #[test]
    fn vision_starts_anew_after_a_pause_and_in_another_framing() {
        if outline().is_none() {
            return; // macOS 11
        }
        let (mut apple, start) = (Apple::new().unwrap(), Instant::now());
        let frame = Duration::from_millis(33);
        // Kept, so that a new one can't lie where an old one was.
        let mut asked: Vec<[Retained<AnyObject>; 2]> = Vec::new();
        let mut anew = |after: Duration, framing| {
            let at = start + after;
            let asking = apple.asking(Of { at, framing }).unwrap();
            let is = [asking.request.clone(), asking.handler.clone()];
            let same = asked.last().is_some_and(|was| {
                (0..2).any(|i| Retained::as_ptr(&was[i]) == Retained::as_ptr(&is[i]))
            });
            asked.push(is);
            !same
        };
        assert!(anew(frame, 0));
        assert!(!anew(2 * frame, 0), "it goes on");
        assert!(anew(3 * frame, 1), "another framing");
        assert!(!anew(4 * frame, 1));
        assert!(!anew(4 * frame + FRESH, 1));
        assert!(anew(5 * frame + 2 * FRESH, 1), "a pause");
    }

    #[test]
    fn a_mac_that_is_awake_counts_no_sleep() {
        let before = asleep();
        std::thread::sleep(Duration::from_millis(5));
        let more = asleep().saturating_sub(before);
        assert!(
            more < Duration::from_millis(5),
            "awake all the while: {more:?}"
        );
    }

    /// Through Vision itself: outlines of its own size, one after another, of a frame of any
    /// size, and nobody in a picture without anybody.
    #[test]
    #[ignore = "asks Vision, which a virtual machine may not have: run by hand on a Mac"]
    fn vision_gives_an_outline_of_every_frame() {
        let mut apple = outline().expect("macOS 12 or later")().unwrap();
        for (framing, (w, h)) in [(0, (1280, 720)), (1, (640, 360)), (2, (960, 720))] {
            for n in 0..3 {
                let mut frame = I420::new(w, h);
                frame.fill_pattern(n);
                let of = Of {
                    at: Instant::now(),
                    framing,
                };
                let found = apple.segment(&frame, of).unwrap();
                assert_eq!((found.w, found.h), (512, 384));
                assert!(found.pixels.iter().all(|&m| m < 128), "nobody is there");
            }
        }
        // As it's tried on the side: what counts is under `finder::QUICK` on this Mac.
        let mut frame = I420::new(1280, 720);
        for n in 0..5 {
            std::thread::sleep(Duration::from_millis(500));
            frame.fill_pattern(n);
            let at = Instant::now();
            apple.segment(&frame, Of { at, framing: 3 }).unwrap();
            println!("after a pause: {:?}", at.elapsed());
        }
    }
}
