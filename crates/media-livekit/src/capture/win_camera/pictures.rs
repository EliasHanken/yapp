//! A camera's picture as Windows hands it over, made into the I420 that is sent: the
//! encoder on Windows takes I420, and so do the effects (camera plan, "Effects").

use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::prelude::I420Buffer;

use crate::capture::{FrameSize, fit_within};

/// How the bytes of an uncompressed picture are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pixels {
    /// A plane of brightness, then one of colour pairs at half the size each way.
    Nv12,
    /// One plane: two pixels' brightness and their shared colour in four bytes.
    Yuy2,
}

/// The pictures being delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Layout {
    pub(super) pixels: Pixels,
    /// The size stored, which a decoder may pad (1088 lines for 1080).
    pub(super) stored: FrameSize,
    /// The part with the picture in it, from the top left.
    pub(super) visible: FrameSize,
    /// From one line to the next, in bytes, where the buffer itself doesn't say.
    pub(super) stride: usize,
}

impl Layout {
    /// `aperture` and `stride` are what the format says, if it does.
    pub(super) fn new(
        pixels: Pixels,
        stored: FrameSize,
        aperture: Option<FrameSize>,
        stride: Option<i32>,
    ) -> Layout {
        // Colour comes for pairs of pixels and lines, so an odd one out is left off.
        let even = |shown: u32, stored: u32| shown.min(stored) & !1;
        let shown = aperture.unwrap_or(stored);
        let width = stored.width as usize;
        let least = match pixels {
            Pixels::Nv12 => width,
            // Whole pairs.
            Pixels::Yuy2 => width.div_ceil(2) * 4,
        };
        Layout {
            pixels,
            stored,
            visible: FrameSize {
                width: even(shown.width, stored.width),
                height: even(shown.height, stored.height),
            },
            // A negative one means upside down, which only RGB is.
            stride: stride
                .and_then(|s| usize::try_from(s).ok())
                .filter(|s| *s >= least)
                .unwrap_or(least),
        }
    }
}

/// The size of the picture inside a padded one, from the bytes of Media Foundation's
/// `MFVideoArea`: two offsets (a fraction and a whole number, 16 bits each), then a
/// width and a height of 32 bits. `None` for one that doesn't start at the top left
/// (no camera is known to) or makes no sense: the whole picture is used then.
pub(super) fn aperture(area: &[u8; 16]) -> Option<FrameSize> {
    let long = |at: usize| {
        let bytes: [u8; 4] = area.get(at..at + 4)?.try_into().ok()?;
        Some(i32::from_le_bytes(bytes))
    };
    let side = |at: usize| u32::try_from(long(at)?).ok().filter(|side| *side > 0);
    if long(0)? != 0 || long(4)? != 0 {
        return None;
    }
    Some(FrameSize {
        width: side(8)?,
        height: side(12)?,
    })
}

/// The picture in `bytes`, `stride` bytes a line, scaled down to fit `max` (never up).
/// `None` if `bytes` don't hold a whole picture.
pub(super) fn to_i420(
    bytes: &[u8],
    layout: &Layout,
    stride: usize,
    max: FrameSize,
) -> Option<I420Buffer> {
    let FrameSize { width, height } = layout.visible;
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    // A new buffer each picture: the encoder may still be reading the last one.
    let mut buffer = I420Buffer::new(width, height);
    let (stride_y, stride_u, stride_v) = buffer.strides();
    let (y, u, v) = buffer.data_mut();
    match layout.pixels {
        Pixels::Nv12 => {
            // The colour starts below every stored line, shown or not.
            let colour_at = stride.checked_mul(layout.stored.height as usize)?;
            let (bright, colour) = bytes.split_at_checked(colour_at)?;
            if stride < w || colour.len() < stride.checked_mul(h / 2)? {
                return None;
            }
            let stride = u32::try_from(stride).ok()?;
            yuv_helper::nv12_to_i420(
                bright,
                stride,
                colour,
                stride,
                y,
                stride_y,
                u,
                stride_u,
                v,
                stride_v,
                width as i32,
                height as i32,
            );
        }
        Pixels::Yuy2 => {
            if stride < w * 2 || bytes.len() < stride.checked_mul(h)? {
                return None;
            }
            yuy2_to_i420(
                bytes,
                stride,
                layout.visible,
                (y, stride_y as usize),
                (u, stride_u as usize),
                (v, stride_v as usize),
            );
        }
    }
    let fit = fit_within(layout.visible, max);
    if fit == layout.visible {
        Some(buffer)
    } else {
        Some(buffer.scale(fit.width as i32, fit.height as i32))
    }
}

/// Unpack a `size` (both sides even) picture of YUY2 into planes, each with its stride.
/// The SDK has libyuv's other conversions but not this one. The two lines that share a
/// line of colour in I420 have one each here: their average is taken.
fn yuy2_to_i420(
    bytes: &[u8],
    stride: usize,
    size: FrameSize,
    (y, stride_y): (&mut [u8], usize),
    (u, stride_u): (&mut [u8], usize),
    (v, stride_v): (&mut [u8], usize),
) {
    let (w, h) = (size.width as usize, size.height as usize);
    let average = |a: u8, b: u8| (u16::from(a) + u16::from(b)).div_ceil(2) as u8;
    let line_pairs = bytes
        .chunks(stride * 2)
        .zip(y.chunks_mut(stride_y * 2))
        .zip(u.chunks_mut(stride_u).zip(v.chunks_mut(stride_v)))
        .take(h / 2);
    for ((from, y), (u, v)) in line_pairs {
        let (top, bottom) = from.split_at(stride);
        let (y_top, y_bottom) = y.split_at_mut(stride_y);
        let from = top[..w * 2].as_chunks().0.iter();
        let from = from.zip(bottom[..w * 2].as_chunks().0);
        let to = y_top[..w].as_chunks_mut().0.iter_mut();
        let to = to.zip(y_bottom[..w].as_chunks_mut().0);
        for (((a, b), (y_a, y_b)), (u, v)) in from.zip(to).zip(u.iter_mut().zip(v)) {
            let (&[a_1, a_u, a_2, a_v], &[b_1, b_u, b_2, b_v]) = (a, b);
            *y_a = [a_1, a_2];
            *y_b = [b_1, b_2];
            *u = average(a_u, b_u);
            *v = average(a_v, b_v);
        }
    }
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::prelude::VideoBuffer;

    use super::*;

    const HD: FrameSize = FrameSize {
        width: 1280,
        height: 720,
    };
    /// What pads a line or a picture: seen in the result, it shows a mistake.
    const PADDING: u8 = 0xEE;

    fn size(width: u32, height: u32) -> FrameSize {
        FrameSize { width, height }
    }

    /// The planes of `buffer` with their strides taken out.
    fn planes(buffer: &I420Buffer) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (w, h) = (buffer.width() as usize, buffer.height() as usize);
        let (sy, su, sv) = buffer.strides();
        let (y, u, v) = buffer.data();
        let tight = |plane: &[u8], stride: u32, w: usize, h: usize| -> Vec<u8> {
            plane
                .chunks(stride as usize)
                .take(h)
                .flat_map(|line| line[..w].to_vec())
                .collect()
        };
        (
            tight(y, sy, w, h),
            tight(u, su, w / 2, h / 2),
            tight(v, sv, w / 2, h / 2),
        )
    }

    #[test]
    fn nv12_keeps_its_pixels_without_the_padding_of_lines_and_picture() {
        // 4×2 shown of 4×4 stored, six bytes a line.
        let p = PADDING;
        #[rustfmt::skip]
        let bytes = [
            1, 2, 3, 4, p, p,
            5, 6, 7, 8, p, p,
            p, p, p, p, p, p,
            p, p, p, p, p, p,
            10, 20, 11, 21, p, p,
            p, p, p, p, p, p,
        ];
        let layout = Layout::new(Pixels::Nv12, size(4, 4), Some(size(4, 2)), None);
        let buffer = to_i420(&bytes, &layout, 6, HD).unwrap();
        assert_eq!((buffer.width(), buffer.height()), (4, 2));
        let (y, u, v) = planes(&buffer);
        assert_eq!(y, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!((u, v), (vec![10, 11], vec![20, 21]));
    }

    #[test]
    fn yuy2_keeps_every_brightness_and_averages_the_colour_of_two_lines() {
        let p = PADDING;
        #[rustfmt::skip]
        let bytes = [
            1, 10, 2, 20, 3, 30, 4, 40, p, p,
            5, 20, 6, 41, 7, 30, 8, 60, p, p,
        ];
        let layout = Layout::new(Pixels::Yuy2, size(4, 2), None, None);
        let buffer = to_i420(&bytes, &layout, 10, HD).unwrap();
        let (y, u, v) = planes(&buffer);
        assert_eq!(y, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(u, [15, 30]);
        assert_eq!(v, [31, 50], "rounded, not cut off");
    }

    #[test]
    fn a_picture_cut_short_is_dropped_not_read_past_its_end() {
        for pixels in [Pixels::Nv12, Pixels::Yuy2] {
            let layout = Layout::new(pixels, size(64, 32), None, None);
            let whole = match pixels {
                Pixels::Nv12 => 64 * 32 * 3 / 2,
                Pixels::Yuy2 => 64 * 32 * 2,
            };
            let bytes = vec![128; whole];
            assert!(to_i420(&bytes, &layout, layout.stride, HD).is_some());
            assert!(to_i420(&bytes[1..], &layout, layout.stride, HD).is_none());
            assert!(to_i420(&[], &layout, layout.stride, HD).is_none());
            assert!(
                to_i420(&bytes, &layout, layout.stride - 1, HD).is_none(),
                "a line shorter than its pixels"
            );
            assert!(to_i420(&bytes, &layout, usize::MAX, HD).is_none());
        }
    }

    #[test]
    fn a_picture_without_a_size_is_dropped() {
        for empty in [size(0, 0), size(0, 720), size(1280, 1)] {
            let layout = Layout::new(Pixels::Nv12, empty, None, None);
            assert!(to_i420(&[0; 4096], &layout, layout.stride, HD).is_none());
        }
    }

    #[test]
    fn a_bigger_picture_is_scaled_down_to_fit_and_a_smaller_one_left_alone() {
        let of = |w: u32, h: u32| {
            let layout = Layout::new(Pixels::Nv12, size(w, h), None, None);
            let bytes = vec![128; (w * h * 3 / 2) as usize];
            let buffer = to_i420(&bytes, &layout, layout.stride, HD).unwrap();
            (buffer.width(), buffer.height())
        };
        assert_eq!(of(1920, 1080), (1280, 720));
        assert_eq!(of(1600, 1200), (960, 720));
        assert_eq!(of(640, 480), (640, 480));
    }

    #[test]
    fn an_odd_side_loses_its_last_pixel_as_colour_comes_in_pairs() {
        let layout = Layout::new(Pixels::Nv12, size(6, 6), Some(size(5, 3)), None);
        assert_eq!(layout.visible, size(4, 2));
    }

    #[test]
    fn a_picture_is_never_shown_bigger_than_it_is_stored() {
        let layout = Layout::new(Pixels::Nv12, size(640, 480), Some(size(1280, 720)), None);
        assert_eq!(layout.visible, size(640, 480));
    }

    #[test]
    fn the_stride_is_the_formats_own_or_the_least_that_fits_a_line() {
        let stride = |pixels, said| Layout::new(pixels, size(640, 480), None, said).stride;
        assert_eq!(stride(Pixels::Nv12, None), 640);
        assert_eq!(stride(Pixels::Yuy2, None), 1280);
        assert_eq!(stride(Pixels::Nv12, Some(704)), 704);
        assert_eq!(
            stride(Pixels::Nv12, Some(-640)),
            640,
            "upside down is for RGB only"
        );
    }

    #[test]
    fn the_aperture_is_read_only_where_it_starts_at_the_top_left() {
        let area = |x: i16, y: i16, w: i32, h: i32| {
            let mut bytes = [0; 16];
            bytes[2..4].copy_from_slice(&x.to_le_bytes());
            bytes[6..8].copy_from_slice(&y.to_le_bytes());
            bytes[8..12].copy_from_slice(&w.to_le_bytes());
            bytes[12..].copy_from_slice(&h.to_le_bytes());
            bytes
        };
        assert_eq!(aperture(&area(0, 0, 1920, 1080)), Some(size(1920, 1080)));
        assert_eq!(aperture(&area(0, 4, 1920, 1080)), None);
        assert_eq!(aperture(&area(0, 0, 0, 1080)), None);
        assert_eq!(aperture(&area(0, 0, -5, 1080)), None);
    }
}
