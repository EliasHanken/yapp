//! Stills on Windows, for quick capture: one frame of each display from the SDK's desktop
//! capturer, which sharing uses too ([`super::desktop`]). As on macOS a still is of the
//! whole display, this app's main window included; only the windows the caller names are
//! left out, once they're kept out of captures ([`super::still::keep_out_of_captures`]).
//!
//! Windows asks nobody: any program may look at the screen. So it's allowed from the start,
//! and there's nothing to ask for.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use livekit::webrtc::desktop_capturer::{
    CaptureError as SdkError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
    DesktopFrame,
};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, HMONITOR, MONITORINFO, MONITORINFOEXW,
};

use super::CaptureError;
use super::leave_out::windows as our_windows;
use super::still::{Still, StillOf, StillSource, those_taken, without_gaps};

/// How long a display may take to give its picture.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Between asks for it: Windows Graphics Capture has none at once.
const ASK_EVERY: Duration = Duration::from_millis(5);

/// This computer's displays.
#[derive(Debug, Clone, Copy)]
pub struct DesktopStills(());

impl DesktopStills {
    /// `None` before Windows 10 2004: our own windows would be in the pictures.
    pub fn new() -> Option<Self> {
        our_windows::supported().then_some(DesktopStills(()))
    }
}

impl StillSource for DesktopStills {
    fn permitted(&self) -> bool {
        true
    }

    fn ask(&self) {}

    fn stills(&self, displays: &[StillOf], leave_out: &[u64]) -> Result<Vec<Still>, CaptureError> {
        our_windows::still_out(leave_out);
        // All at once, so they show one moment.
        let answers = std::thread::scope(|s| {
            let taking: Vec<_> = (displays.iter())
                .map(|of| {
                    s.spawn(|| {
                        let screen = number_of(of.display).ok_or(CaptureError::NotFound)?;
                        let taken = picture(DesktopCaptureSourceType::Screen, screen)?;
                        Ok(Still {
                            display: of.display,
                            ..taken
                        })
                    })
                })
                .collect();
            (taking.into_iter())
                .map(|taken| {
                    let ended = |_| Err(CaptureError::Failed("the capturer stopped".into()));
                    taken.join().unwrap_or_else(ended)
                })
                .collect()
        });
        those_taken(answers)
    }
}

/// The capturer's number for `display`, an `HMONITOR`; `None` if it's gone. The capturer
/// counts the graphics cards' outputs as Windows lists them, those without a display too.
fn number_of(display: u64) -> Option<u64> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let place = (&raw mut info).cast::<MONITORINFO>();
    // SAFETY: Windows checks the handle, and writes as much as the structure says it has
    // room for.
    let there = unsafe { GetMonitorInfoW(HMONITOR(display as *mut c_void), place) };
    if !there.as_bool() {
        return None;
    }
    (0..)
        .map_while(|number| {
            let mut output = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: a structure of ours that says its own size, only written during the
            // call.
            let there = unsafe { EnumDisplayDevicesW(None, number, &mut output, 0) };
            there.as_bool().then_some((number, output.DeviceName))
        })
        .find(|(_, name)| *name == info.szDevice)
        .map(|(number, _)| u64::from(number))
}

/// One picture of the capturer's screen or window `id`, without the mouse pointer.
fn picture(kind: DesktopCaptureSourceType, id: u64) -> Result<Still, CaptureError> {
    let mut options = DesktopCapturerOptions::new(kind);
    options.set_include_cursor(false);
    let mut capturer = DesktopCapturer::new(options)
        .ok_or_else(|| CaptureError::Failed("this computer can't capture its screen".into()))?;
    // Only the one asked for is looked at.
    let source = (capturer.get_source_list().into_iter())
        .find(|source| source.id() == id)
        .ok_or(CaptureError::NotFound)?;
    let (say, answer) = mpsc::channel();
    capturer.start_capture(Some(source), move |result| {
        let answer = match result {
            Ok(frame) => still_in(id, &frame),
            // Nothing yet: the next ask may bring one.
            Err(SdkError::Temporary) => return,
            Err(SdkError::Permanent) => Err(CaptureError::NotFound),
        };
        let _ = say.send(answer);
    });
    let by = Instant::now() + ANSWER_TIMEOUT;
    loop {
        // Grabs and calls back before returning.
        capturer.capture_frame();
        if let Ok(answer) = answer.try_recv() {
            return answer;
        }
        if Instant::now() >= by {
            return Err(CaptureError::Failed("no picture came from it".into()));
        }
        std::thread::sleep(ASK_EVERY);
    }
}

fn still_in(display: u64, frame: &DesktopFrame) -> Result<Still, CaptureError> {
    let broken = || CaptureError::Failed("the picture came broken".into());
    let size = |side: i32| u32::try_from(side).map_err(|_| broken());
    let (width, height) = (size(frame.width())?, size(frame.height())?);
    let stride = frame.stride() as usize;
    let mut bgra =
        without_gaps(frame.data(), stride, width as usize, height as usize).ok_or_else(broken)?;
    // A screen has nothing behind it, but Windows leaves this byte as it likes.
    let (pixels, _) = bgra.as_chunks_mut::<4>();
    pixels.iter_mut().for_each(|pixel| pixel[3] = 0xFF);
    Ok(Still {
        display,
        width,
        height,
        bgra,
    })
}

#[cfg(test)]
mod tests;
