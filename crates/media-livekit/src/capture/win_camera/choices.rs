//! Which of a camera's formats to open, and what Windows' error codes mean here, as
//! plain data.

use yapp_client_core::call::CaptureEnd;

use crate::capture::camera::{CameraFormat, IN_USE, RATE_SLACK, choose_format};
use crate::capture::{CaptureError, FrameSize};

/// How a camera packs the pictures it sends, of the ways we can use. A format packed
/// any other way (infrared, depth, H.264) isn't offered to [`choose`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Packing {
    Nv12,
    Yuy2,
    /// Compressed, one JPEG a picture: what most USB cameras send 720p30 as. Media
    /// Foundation's decoder unpacks it.
    Mjpg,
}

/// One of the formats a camera lists. Windows lists each frame rate as a format of its
/// own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct NativeFormat {
    pub(super) packing: Packing,
    pub(super) size: FrameSize,
    /// Frames a second.
    pub(super) rate: f64,
}

/// Which of a camera's `formats` to open for pictures up to `want` at `fps`, by the
/// same rules as on macOS ([`choose_format`]), and of its frame rates the slowest that
/// keeps up. A format we can't use is `None`, so that the index returned is the
/// camera's own.
pub(super) fn choose(formats: &[Option<NativeFormat>], want: FrameSize, fps: u32) -> Option<usize> {
    // The formats that differ only in frame rate, together: each its index and rate.
    let mut alike: Vec<(NativeFormat, Vec<(usize, f64)>)> = Vec::new();
    for (i, format) in formats.iter().enumerate() {
        let Some(format) = *format else { continue };
        let same =
            |(f, _): &&mut (NativeFormat, _)| (f.packing, f.size) == (format.packing, format.size);
        match alike.iter_mut().find(same) {
            Some((_, rates)) => rates.push((i, format.rate)),
            None => alike.push((format, vec![(i, format.rate)])),
        }
    }
    let described: Vec<CameraFormat> = alike
        .iter()
        .map(|(format, rates)| CameraFormat {
            size: format.size,
            rates: rates.iter().map(|&(_, rate)| (rate, rate)).collect(),
            nv12: format.packing == Packing::Nv12,
        })
        .collect();
    let (_, rates) = alike.get(choose_format(&described, want, fps)?.format)?;
    let slowest = |a: &&(usize, f64), b: &&(usize, f64)| a.1.total_cmp(&b.1);
    rates
        .iter()
        .filter(|(_, rate)| rate + RATE_SLACK >= f64::from(fps))
        .min_by(slowest)
        .or_else(|| rates.iter().max_by(slowest))
        .map(|&(i, _)| i)
}

/// Media Foundation packs two 32-bit numbers into one attribute: a width and a height,
/// or a frame rate's two halves.
pub(super) fn unpacked(both: u64) -> (u32, u32) {
    ((both >> 32) as u32, both as u32)
}

/// Frames a second from a packed frame rate; 0 where the camera gives none.
pub(super) fn frames_a_second(packed: u64) -> f64 {
    match unpacked(packed) {
        (_, 0) => 0.0,
        (frames, seconds) => f64::from(frames) / f64::from(seconds),
    }
}

/// What a Windows error code says about a camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meaning {
    /// Another app has it.
    InUse,
    /// It couldn't be started: mostly another app has it, but it may also be a USB
    /// socket without the bandwidth for it.
    DidNotStart,
    /// It isn't connected any more.
    Gone,
    /// Windows' privacy settings keep it from desktop apps, or from everyone.
    Forbidden,
    Other,
}

/// The codes, from `mferror.h` and `winerror.h` (the latter as `HRESULT`s). A list from
/// the documentation: which of them each camera and driver gives is for a real PC to
/// show, so an unplugged camera is told by more than its code ([`end_reason`]).
fn meaning(code: i32) -> Meaning {
    match code as u32 {
        // MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED, ERROR_SHARING_VIOLATION, ERROR_BUSY
        0xC00D_3EA3 | 0x8007_0020 | 0x8007_00AA => Meaning::InUse,
        // MF_E_HW_MFT_FAILED_START_STREAMING
        0xC00D_3704 => Meaning::DidNotStart,
        // MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED, MF_E_NO_CAPTURE_DEVICES_AVAILABLE,
        // ERROR_FILE_NOT_FOUND, ERROR_NO_SUCH_DEVICE, ERROR_DEVICE_NOT_CONNECTED,
        // ERROR_DEVICE_REMOVED
        0xC00D_3EA2 | 0xC00D_ABE0 | 0x8007_0002 | 0x8007_01B1 | 0x8007_048F | 0x8007_0651 => {
            Meaning::Gone
        }
        // E_ACCESSDENIED, as Microsoft documents for the privacy switch
        0x8007_0005 => Meaning::Forbidden,
        _ => Meaning::Other,
    }
}

/// What to tell the person: what Windows `said`, or the `code` where it has no words
/// (it has none for Media Foundation's own).
fn words(code: i32, said: &str) -> String {
    match said.trim() {
        "" => format!("the camera stopped working ({code:#010X})"),
        said => said.to_owned(),
    }
}

fn did_not_start() -> String {
    format!("the camera didn't start ({IN_USE}?)")
}

/// Why a camera couldn't be opened, from the error's `code` and what it `said`.
pub(super) fn start_error(code: i32, said: &str) -> CaptureError {
    match meaning(code) {
        Meaning::InUse => CaptureError::Failed(IN_USE.into()),
        Meaning::DidNotStart => CaptureError::Failed(did_not_start()),
        Meaning::Gone => CaptureError::NotFound,
        Meaning::Forbidden => CaptureError::NotPermitted,
        Meaning::Other => CaptureError::Failed(words(code, said)),
    }
}

/// Why a running camera stopped, from the error's `code` and what it `said`;
/// `still_there`: whether Windows still lists the camera. One it doesn't was unplugged,
/// whatever the code.
pub(super) fn end_reason(code: i32, said: &str, still_there: bool) -> CaptureEnd {
    match meaning(code) {
        _ if !still_there => CaptureEnd::SourceClosed,
        Meaning::Gone => CaptureEnd::SourceClosed,
        Meaning::InUse => CaptureEnd::Failed(IN_USE.into()),
        Meaning::DidNotStart => CaptureEnd::Failed(did_not_start()),
        Meaning::Forbidden => CaptureEnd::Failed("YAPP may no longer use the camera".into()),
        Meaning::Other => CaptureEnd::Failed(words(code, said)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: FrameSize = FrameSize {
        width: 1280,
        height: 720,
    };

    fn format(packing: Packing, width: u32, height: u32, rate: f64) -> Option<NativeFormat> {
        Some(NativeFormat {
            packing,
            size: FrameSize { width, height },
            rate,
        })
    }

    #[test]
    fn a_usb_camera_opens_at_720p30_in_mjpg_rather_than_slow_and_uncompressed() {
        let formats = [
            format(Packing::Yuy2, 640, 480, 30.0),
            format(Packing::Yuy2, 1280, 720, 10.0),
            format(Packing::Mjpg, 1280, 720, 30.00003),
            format(Packing::Mjpg, 1920, 1080, 30.00003),
        ];
        assert_eq!(choose(&formats, HD, 30), Some(2));
    }

    #[test]
    fn nv12_is_taken_before_what_needs_converting() {
        let formats = [
            format(Packing::Mjpg, 1280, 720, 30.0),
            format(Packing::Nv12, 1280, 720, 30.0),
            format(Packing::Yuy2, 1280, 720, 30.0),
        ];
        assert_eq!(choose(&formats, HD, 30), Some(1));
    }

    #[test]
    fn of_one_size_listed_once_a_frame_rate_the_one_asked_for_is_opened() {
        let formats = [
            format(Packing::Nv12, 1280, 720, 60.0),
            format(Packing::Nv12, 1280, 720, 30.0),
            format(Packing::Nv12, 1280, 720, 15.0),
        ];
        assert_eq!(choose(&formats, HD, 30), Some(1), "not 60: twice the work");
        assert_eq!(
            choose(&[formats[2], formats[0]], HD, 30),
            Some(1),
            "60 rather than 15: motion matters more"
        );
        assert_eq!(choose(&formats[..1], HD, 30), Some(0), "60 is all it has");
    }

    #[test]
    fn a_format_we_cant_use_is_never_picked_and_the_index_stays_the_cameras_own() {
        let formats = [None, None, format(Packing::Yuy2, 640, 480, 30.0), None];
        assert_eq!(choose(&formats, HD, 30), Some(2));
        assert_eq!(choose(&[None], HD, 30), None);
        assert_eq!(choose(&[], HD, 30), None);
    }

    #[test]
    fn a_packed_size_or_frame_rate_reads_high_half_first() {
        assert_eq!(unpacked((1280 << 32) | 720), (1280, 720));
        assert_eq!(frames_a_second((30_000 << 32) | 1_001), 30_000.0 / 1_001.0);
        assert_eq!(frames_a_second(30 << 32), 0.0, "no denominator, no rate");
    }

    const ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;
    const PREEMPTED: i32 = 0xC00D_3EA3_u32 as i32;
    const INVALIDATED: i32 = 0xC00D_3EA2_u32 as i32;
    const DID_NOT_START: i32 = 0xC00D_3704_u32 as i32;
    const SHARING_VIOLATION: i32 = 0x8007_0020_u32 as i32;
    const NOT_CONNECTED: i32 = 0x8007_048F_u32 as i32;
    const UNKNOWN: i32 = 0x8000_4005_u32 as i32;

    #[test]
    fn the_privacy_switch_turned_off_is_a_permission_not_given() {
        assert_eq!(
            start_error(ACCESS_DENIED, "Access is denied."),
            CaptureError::NotPermitted
        );
    }

    #[test]
    fn a_camera_another_app_has_says_so_in_the_same_words_as_on_macos() {
        for code in [PREEMPTED, SHARING_VIOLATION] {
            assert_eq!(start_error(code, "x"), CaptureError::Failed(IN_USE.into()));
        }
        // Windows' word for "couldn't start": mostly another app, but not only.
        assert_eq!(
            start_error(DID_NOT_START, "x"),
            CaptureError::Failed(format!("the camera didn't start ({IN_USE}?)"))
        );
    }

    #[test]
    fn a_camera_gone_before_it_opened_isnt_found() {
        for code in [INVALIDATED, NOT_CONNECTED] {
            assert_eq!(start_error(code, "x"), CaptureError::NotFound);
        }
    }

    #[test]
    fn an_unknown_error_keeps_windows_words_or_its_code_where_there_are_none() {
        assert_eq!(
            start_error(UNKNOWN, "Unspecified error"),
            CaptureError::Failed("Unspecified error".into())
        );
        assert_eq!(
            start_error(UNKNOWN, " "),
            CaptureError::Failed("the camera stopped working (0x80004005)".into())
        );
    }

    #[test]
    fn a_camera_unplugged_ends_as_it_does_on_macos_whatever_the_code() {
        assert_eq!(end_reason(INVALIDATED, "x", true), CaptureEnd::SourceClosed);
        for code in [UNKNOWN, DID_NOT_START, 0] {
            assert_eq!(
                end_reason(code, "x", false),
                CaptureEnd::SourceClosed,
                "Windows no longer lists it: unplugged"
            );
        }
    }

    #[test]
    fn a_camera_taken_or_forbidden_while_on_says_why() {
        assert_eq!(
            end_reason(PREEMPTED, "x", true),
            CaptureEnd::Failed(IN_USE.into())
        );
        assert_eq!(
            end_reason(ACCESS_DENIED, "x", true),
            CaptureEnd::Failed("YAPP may no longer use the camera".into())
        );
        assert_eq!(
            end_reason(UNKNOWN, "it said this", true),
            CaptureEnd::Failed("it said this".into())
        );
    }
}
