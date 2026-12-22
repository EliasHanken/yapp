//! From a still to the file that's sent: cut out, encoded as a PNG with nothing in it but
//! the pixels, and named by when it was taken.

use std::io::Cursor;
use std::sync::Arc;

use gpui::RenderImage;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder as _, RgbImage};
use yapp_client_core::Picture;

use super::region::Crop;
use crate::attachments::fit_within;

/// How wide and high the picture is drawn on the card, at most, in points.
pub(crate) const PREVIEW: (f32, f32) = (388.0, 190.0);

/// Something went wrong making the file. Never expected: the picture is ours.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PictureError {
    #[error("that part isn't in the picture")]
    Outside,
    #[error("the picture couldn't be made: {0}")]
    Encode(#[from] image::ImageError),
}

/// A picture ready to send, and a smaller one to show of it.
#[derive(Clone)]
pub(crate) struct Capture {
    pub file: Arc<Picture>,
    /// Its size in pixels.
    pub width: u32,
    pub height: u32,
    pub preview: Arc<RenderImage>,
}

/// Cut `part` out of a still's `bgra` pixels (rows of `width`) and make the file, taken
/// `at`. Takes a moment for a whole display: off the UI thread.
pub(crate) fn capture(
    bgra: &[u8],
    width: u32,
    part: Crop,
    at: &jiff::civil::DateTime,
) -> Result<Capture, PictureError> {
    let picture = cut(bgra, width, part).ok_or(PictureError::Outside)?;
    let mut bytes = Vec::new();
    // Quick rather than small: a whole 5K display should be ready before you've picked
    // where it goes.
    PngEncoder::new_with_quality(
        Cursor::new(&mut bytes),
        CompressionType::Fast,
        FilterType::Adaptive,
    )
    .write_image(
        picture.as_raw(),
        picture.width(),
        picture.height(),
        ExtendedColorType::Rgb8,
    )?;
    Ok(Capture {
        file: Arc::new(Picture {
            name: name(at),
            bytes,
        }),
        width: part.width,
        height: part.height,
        preview: preview(&picture),
    })
}

/// The pixels of `part`, without the alpha a screen doesn't have; `None` if any of it
/// lies outside.
fn cut(bgra: &[u8], width: u32, part: Crop) -> Option<RgbImage> {
    if part.x.checked_add(part.width)? > width {
        return None;
    }
    let line = width as usize * 4;
    let (left, wide) = (part.x as usize * 4, part.width as usize * 4);
    let mut rgb = Vec::with_capacity(part.width as usize * part.height as usize * 3);
    for y in part.y..part.y.checked_add(part.height)? {
        let from = y as usize * line + left;
        for pixel in bgra.get(from..from + wide)?.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }
    RgbImage::from_raw(part.width, part.height, rgb)
}

/// `picture` small enough for the card, sharp at two pixels a point, as GPUI draws it.
fn preview(picture: &RgbImage) -> Arc<RenderImage> {
    let (w, h) = fit_within(
        picture.width(),
        picture.height(),
        PREVIEW.0 * 2.0,
        PREVIEW.1 * 2.0,
    );
    let small = image::imageops::thumbnail(picture, w as u32, h as u32);
    let mut bgra = image::DynamicImage::ImageRgb8(small).into_rgba8();
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]))
}

/// "Capture 2026-12-22 at 15.30.12.png": when, and nothing else about you or the screen.
fn name(at: &jiff::civil::DateTime) -> String {
    format!(
        "Capture {} at {}.png",
        at.strftime("%Y-%m-%d"),
        at.strftime("%H.%M.%S")
    )
}

#[cfg(test)]
mod tests {
    use yapp_media_livekit::capture::still::{StillOf, StillSource as _, TestStills};

    use super::*;

    fn at() -> jiff::civil::DateTime {
        jiff::civil::date(2026, 12, 22).at(15, 30, 12, 0)
    }

    fn still() -> yapp_media_livekit::capture::still::Still {
        let of = StillOf {
            display: 1,
            width: 150.0,
            height: 120.0,
        };
        TestStills::default().stills(&[of]).unwrap().remove(0)
    }

    #[test]
    fn the_file_holds_exactly_the_part_chosen_and_its_colours() {
        let still = still();
        let part = Crop {
            x: 90,
            y: 37,
            width: 25,
            height: 70,
        };
        let made = capture(&still.bgra, still.width, part, &at()).unwrap();
        assert_eq!((made.width, made.height), (25, 70));
        let back = image::load_from_memory(&made.file.bytes).unwrap().to_rgb8();
        assert_eq!(back.dimensions(), (25, 70));
        for (x, y, pixel) in back.enumerate_pixels() {
            let [b, g, r, _] = TestStills::pixel(0, 90 + x, 37 + y);
            assert_eq!(pixel.0, [r, g, b], "{x},{y}");
        }
    }

    #[test]
    fn the_file_says_nothing_but_the_picture() {
        let still = still();
        let made = capture(
            &still.bgra,
            still.width,
            super::super::region::whole((300, 240)),
            &at(),
        );
        let bytes = made.unwrap().file.bytes.clone();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let mut rest = &bytes[8..];
        while !rest.is_empty() {
            let length = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            let kind = std::str::from_utf8(&rest[4..8]).unwrap();
            assert!(["IHDR", "IDAT", "IEND"].contains(&kind), "{kind}");
            rest = &rest[length + 12..];
        }
    }

    #[test]
    fn its_name_is_only_when_it_was_taken() {
        assert_eq!(name(&at()), "Capture 2026-12-22 at 15.30.12.png");
    }

    #[test]
    fn a_part_outside_the_still_is_refused_not_a_crash() {
        let still = still();
        let part = Crop {
            x: 299,
            y: 0,
            width: 2,
            height: 1,
        };
        assert!(matches!(
            capture(&still.bgra, still.width, part, &at()),
            Err(PictureError::Outside)
        ));
    }
}
