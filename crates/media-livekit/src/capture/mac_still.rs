//! Stills with ScreenCaptureKit's `SCScreenshotManager` (macOS 14), for quick capture.
//! Unlike a share, a still is of the whole display, this app's main window included: it
//! is what the person sees, and they cut out the part to send. Only the windows the
//! caller names (quick capture's own) are left out.
//!
//! Permission: Screen Recording. [`StillSource::permitted`] and [`StillSource::stills`]
//! never prompt; [`StillSource::ask`] does (`CGRequestScreenCaptureAccess`).
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use std::sync::mpsc;

use block2::RcBlock;
use objc2::AllocAnyThread as _;
use objc2::rc::Retained;
use objc2_core_graphics::{
    CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess, kCGColorSpaceSRGB,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVReturnSuccess,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
    SCStreamErrorCode, SCWindow,
};

use super::CaptureError;
use super::mac::{ANSWER_TIMEOUT, Shareable, at_least, in_pixels, shareable};
use super::still::{Still, StillOf, StillSource, those_taken, without_gaps};

/// Four bytes a pixel, as GPUI draws them.
const BGRA: u32 = u32::from_be_bytes(*b"BGRA");

/// This Mac's displays.
#[derive(Debug, Clone, Copy)]
pub struct ScreenshotManager(());

impl ScreenshotManager {
    /// `None` before macOS 14.4, as for sharing.
    pub fn new() -> Option<Self> {
        at_least(14, 4).then_some(ScreenshotManager(()))
    }
}

/// The answer to one screenshot asked for.
type Answer = mpsc::Receiver<Result<Still, CaptureError>>;

impl StillSource for ScreenshotManager {
    fn permitted(&self) -> bool {
        CGPreflightScreenCaptureAccess()
    }

    fn ask(&self) {
        // Its answer is what `permitted` says next; the prompt is answered later.
        CGRequestScreenCaptureAccess();
    }

    fn stills(&self, displays: &[StillOf], leave_out: &[u64]) -> Result<Vec<Still>, CaptureError> {
        if !self.permitted() {
            return Err(CaptureError::NotPermitted);
        }
        let all = shareable(Shareable::Everything)?;
        // SAFETY: plain getters on objects ScreenCaptureKit returned.
        let (there, windows) = unsafe { (all.displays(), all.windows()) };
        let without: Vec<_> = (windows.iter())
            // SAFETY: as above.
            .filter(|w| leave_out.contains(&u64::from(unsafe { w.windowID() })))
            .collect();
        let without = NSArray::from_retained_slice(&without);
        // All asked for before any answer is waited for, so they show one moment.
        let answers: Vec<Result<Answer, CaptureError>> = (displays.iter())
            .map(|of| {
                // SAFETY: as above.
                let display = (there.iter())
                    .find(|d| u64::from(unsafe { d.displayID() }) == of.display)
                    .ok_or(CaptureError::NotFound)?;
                screenshot(of.display, &display, &without)
            })
            .collect();
        let taken = (answers.into_iter())
            .map(|answer| {
                (answer?.recv_timeout(ANSWER_TIMEOUT))
                    .map_err(|_| CaptureError::Failed("ScreenCaptureKit didn't answer".into()))?
            })
            .collect();
        those_taken(taken)
    }
}

/// Ask for a picture of `display`, all of it but the windows `without`, in its own pixels.
fn screenshot(
    id: u64,
    display: &SCDisplay,
    without: &NSArray<SCWindow>,
) -> Result<Answer, CaptureError> {
    // SAFETY: a standard initialiser with a display ScreenCaptureKit gave us; plain
    // getters and setters on fresh objects. The colour space's name is a constant that
    // lives as long as the process.
    let (filter, config) = unsafe {
        let filter: Retained<SCContentFilter> = SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            display,
            without,
        );
        let info = SCShareableContent::infoForFilter(&filter);
        let (rect, scale) = (info.contentRect(), f64::from(info.pointPixelScale()));
        let size =
            in_pixels(rect.size.width, rect.size.height, scale).ok_or(CaptureError::NotFound)?;
        let config = SCStreamConfiguration::new();
        config.setWidth(size.width as usize);
        config.setHeight(size.height as usize);
        config.setPixelFormat(BGRA);
        config.setColorSpaceName(kCGColorSpaceSRGB);
        config.setShowsCursor(false);
        (filter, config)
    };
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes a valid sample buffer, or an error, or null,
        // alive for this call.
        let answer = match unsafe { (sample.as_ref(), error.as_ref()) } {
            (Some(sample), _) => still_in(id, sample),
            (None, Some(e)) => Err(refused(e.code(), e.localizedDescription().to_string())),
            (None, None) => Err(CaptureError::Failed("ScreenCaptureKit said nothing".into())),
        };
        let _ = tx.send(answer);
    });
    // SAFETY: valid objects; the runtime copies the block, which owns all it uses.
    unsafe {
        SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&handler),
        );
    }
    Ok(rx)
}

/// What an error of ScreenCaptureKit's with `code` means here.
fn refused(code: isize, why: String) -> CaptureError {
    match SCStreamErrorCode(code) {
        SCStreamErrorCode::UserDeclined => CaptureError::NotPermitted,
        _ => CaptureError::Failed(why),
    }
}

/// The picture in `sample`, copied out.
fn still_in(display: u64, sample: &CMSampleBuffer) -> Result<Still, CaptureError> {
    // SAFETY: a plain getter on a valid sample buffer.
    let image = unsafe { sample.image_buffer() };
    let picture = image.as_deref().and_then(|buffer| copied(display, buffer));
    picture.ok_or_else(|| CaptureError::Failed("the picture came back empty".into()))
}

fn copied(display: u64, buffer: &CVPixelBuffer) -> Option<Still> {
    if CVPixelBufferGetPixelFormatType(buffer) != BGRA {
        return None;
    }
    let (width, height) = (
        CVPixelBufferGetWidth(buffer),
        CVPixelBufferGetHeight(buffer),
    );
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    // SAFETY: a valid buffer, unlocked below with the same flags.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) }
        != kCVReturnSuccess
    {
        return None;
    }
    let base = CVPixelBufferGetBaseAddress(buffer)
        .cast::<u8>()
        .cast_const();
    let bgra = (!base.is_null()).then(|| {
        // SAFETY: a locked, non-planar buffer holds `height` rows of `stride` bytes at
        // its base address, and nothing writes to them while it's locked.
        let rows = unsafe { std::slice::from_raw_parts(base, stride * height) };
        without_gaps(rows, stride, width, height)
    });
    // SAFETY: locked above with these flags; `rows` isn't used past here.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) };
    Some(Still {
        display,
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
        bgra: bgra.flatten()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // The screenshots themselves are only ever checked by hand: no test may read the
    // screen or make macOS ask for permission.

    #[test]
    fn a_refusal_from_the_system_is_a_missing_permission() {
        let declined = SCStreamErrorCode::UserDeclined.0;
        assert_eq!(refused(declined, "no".into()), CaptureError::NotPermitted);
        assert_eq!(
            refused(declined - 1, "broken".into()),
            CaptureError::Failed("broken".into())
        );
    }
}
