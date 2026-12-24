//! A profile picture made the size it's drawn (#146).
//!
//! GPUI samples an image with a plain linear filter and no mipmaps, so an original photo
//! (often thousands of pixels across) drawn into a 48-pixel square skips most of its
//! pixels and comes out jagged. So we shrink it ourselves, once, with a proper filter, to
//! exactly the device pixels it covers; GPUI then draws it 1:1.
//!
//! A picture is someone else's upload, so it's decoded here under limits, checked from
//! its header before any pixel is decoded: only the formats the server accepts, a
//! bounded size (each copy of a still picture is at most [`MAX_SOURCE_PIXELS`]), and a
//! bounded total for an animation's frames ([`MAX_ANIMATION_PIXELS`], [`MAX_FRAMES`],
//! [`MAX_ANIMATION_TIME`]), so one picture can't take unbounded memory or time.

use std::io::Cursor;
use std::time::{Duration, Instant};

use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::error::{LimitError, LimitErrorKind};
use image::imageops::{self, FilterType};
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageError, ImageFormat, ImageReader,
    Limits, RgbaImage,
};
use yapp_picture_size::NotShown;

/// The largest side we make: bigger than any avatar we draw at 2×.
pub const MAX_SIDE: u32 = 512;
/// The widest or tallest picture we decode at all.
pub const MAX_SOURCE_SIDE: u32 = 8192;
/// The most pixels a picture (or an animation's canvas) may have: a 24-megapixel phone
/// photo fits. Decoding makes up to three full-size copies (the decoder's buffer, a
/// turned copy for EXIF orientation, RGBA), each at most 100 MB at this size.
pub const MAX_SOURCE_PIXELS: u64 = 25_000_000;
/// The most memory the decoder itself may take: one copy of the largest picture at 16
/// bits a channel.
const MAX_DECODE_BYTES: u64 = MAX_SOURCE_PIXELS * 8;
/// The most frames an animated picture keeps; it loops over those.
pub const MAX_FRAMES: usize = 120;
/// The most pixels decoded for all of an animation's frames together (each frame is
/// decoded at the canvas size): a big canvas keeps fewer frames.
pub const MAX_ANIMATION_PIXELS: u64 = 64_000_000;
/// Decoding an animation's frames stops after this long, keeping the frames so far.
pub const MAX_ANIMATION_TIME: Duration = Duration::from_secs(3);

/// Why a picture couldn't be made.
#[derive(Debug, thiserror::Error)]
pub enum RenditionError {
    #[error("not a PNG, JPEG, GIF or WebP image")]
    Unsupported,
    #[error("the picture is {0}×{1} pixels, more than we decode")]
    TooLarge(u32, u32),
    #[error("the picture is damaged")]
    Damaged,
    #[error("decoding the picture: {0}")]
    Decode(#[from] ImageError),
    #[error("the picture has no frames")]
    Empty,
}

/// The device pixels across of a picture drawn `size` points across on a display with
/// this `scale` (2 on Retina): whole pixels, rounded up, within 1..=[`MAX_SIDE`].
pub fn side_px(size: f32, scale: f32) -> u32 {
    let px = (size * scale).ceil();
    if px.is_finite() && px >= 1.0 {
        (px as u32).min(MAX_SIDE)
    } else {
        1
    }
}

/// How many frames of an animation on a `width`×`height` canvas we decode: as many as
/// fit [`MAX_ANIMATION_PIXELS`], at most [`MAX_FRAMES`]; 0 for an empty canvas.
pub fn frames_allowed(width: u32, height: u32) -> usize {
    let canvas = u64::from(width) * u64::from(height);
    if canvas == 0 {
        return 0;
    }
    usize::try_from(MAX_ANIMATION_PIXELS / canvas)
        .unwrap_or(usize::MAX)
        .min(MAX_FRAMES)
}

/// `bytes` (a PNG, JPEG, GIF or WebP) as a square `side` pixels across, cropped to its
/// centre: one frame, or an animation's frames with their timing. RGBA order.
pub fn rendition(bytes: &[u8], side: u32) -> Result<Vec<Frame>, RenditionError> {
    let side = side.clamp(1, MAX_SIDE);
    let format = format_of(bytes)?;
    let frames = match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(limits())?;
            animated(decoder, side)?
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(limits())?;
            if decoder.has_animation() {
                animated(decoder, side)?
            } else {
                vec![still(decoder, side)?]
            }
        }
        ImageFormat::Png | ImageFormat::Jpeg => {
            let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
            reader.limits(limits());
            vec![still(reader.into_decoder()?, side)?]
        }
        _ => return Err(RenditionError::Unsupported),
    };
    if frames.is_empty() {
        return Err(RenditionError::Empty);
    }
    Ok(frames)
}

/// What kind of picture `bytes` are, if they're a whole one.
fn format_of(bytes: &[u8]) -> Result<ImageFormat, RenditionError> {
    let format = image::guess_format(bytes).map_err(|_| RenditionError::Unsupported)?;
    match yapp_picture_size::measure(bytes) {
        Ok(_) => Ok(format),
        Err(NotShown::OtherKind) => Err(RenditionError::Unsupported),
        Err(_) => Err(RenditionError::Damaged),
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits
}

/// Refuse a picture whose header says it's bigger than [`MAX_SOURCE_PIXELS`], before
/// decoding it.
fn check_size(decoder: &impl ImageDecoder) -> Result<(), RenditionError> {
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS {
        return Err(RenditionError::TooLarge(width, height));
    }
    Ok(())
}

/// `bytes` (a PNG, JPEG, GIF or WebP) whole and at its own size, under the same limits; an
/// animation's first frame.
pub(super) fn upright(bytes: &[u8]) -> Result<RgbaImage, RenditionError> {
    let format = format_of(bytes)?;
    match format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP => {
            upright_as(bytes, format)
        }
        _ => Err(RenditionError::Unsupported),
    }
}

/// [`upright`], for a picture that's known to be of this `format`.
pub(super) fn upright_as(bytes: &[u8], format: ImageFormat) -> Result<RgbaImage, RenditionError> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    turned(reader.into_decoder()?)
}

/// One picture, made square.
fn still(decoder: impl ImageDecoder, side: u32) -> Result<Frame, RenditionError> {
    Ok(Frame::new(square(&turned(decoder)?, side)))
}

/// One picture, turned the way its camera says (EXIF orientation).
fn turned(mut decoder: impl ImageDecoder) -> Result<RgbaImage, RenditionError> {
    check_size(&decoder)?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture.into_rgba8())
}

/// An animation's frames, as many as [`frames_allowed`] and [`MAX_ANIMATION_TIME`] let
/// us decode, each made square, keeping their timing.
fn animated<'a, D>(decoder: D, side: u32) -> Result<Vec<Frame>, RenditionError>
where
    D: AnimationDecoder<'a> + ImageDecoder,
{
    check_size(&decoder)?;
    let (width, height) = decoder.dimensions();
    let allowed = frames_allowed(width, height);
    let started = Instant::now();
    let mut frames = Vec::new();
    for frame in decoder.into_frames().take(allowed) {
        let frame = frame?;
        // A frame bigger than the canvas would break the pixel budget.
        if frame.buffer().width() > width || frame.buffer().height() > height {
            return Err(RenditionError::Decode(ImageError::Limits(
                LimitError::from_kind(LimitErrorKind::DimensionError),
            )));
        }
        let delay = frame.delay();
        frames.push(Frame::from_parts(square(frame.buffer(), side), 0, 0, delay));
        if started.elapsed() > MAX_ANIMATION_TIME {
            log::warn!(
                "an animated profile picture took too long: kept {} frames",
                frames.len()
            );
            break;
        }
    }
    Ok(frames)
}

/// `picture`'s centre square, `side` pixels across.
pub(super) fn square(picture: &RgbaImage, side: u32) -> RgbaImage {
    let (width, height) = picture.dimensions();
    let edge = width.min(height).max(1);
    centre(picture, (edge, edge), (side, side))
}

/// The middle of `picture`, `part` big, made `size` big. A big reduction is first averaged
/// down to twice the size (fast, and nothing is skipped), then Lanczos makes the last
/// step sharp.
pub(super) fn centre(picture: &RgbaImage, part: (u32, u32), size: (u32, u32)) -> RgbaImage {
    let (left, top) = (
        picture.width().saturating_sub(part.0) / 2,
        picture.height().saturating_sub(part.1) / 2,
    );
    let centre = imageops::crop_imm(picture, left, top, part.0, part.1);
    let (width, height) = size;
    if part.0 > width * 4 && part.1 > height * 4 {
        let averaged = imageops::thumbnail(&*centre, width * 2, height * 2);
        imageops::resize(&averaged, width, height, FilterType::Lanczos3)
    } else {
        imageops::resize(&*centre, width, height, FilterType::Lanczos3)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use image::codecs::gif::GifEncoder;
    use image::{Delay, ImageEncoder as _, Rgba};

    use super::*;

    pub(crate) fn png(picture: &RgbaImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                picture.as_raw(),
                picture.width(),
                picture.height(),
                image::ExtendedColorType::Rgba8,
            )
            .expect("encoding a test PNG");
        bytes
    }

    #[test]
    fn the_side_is_the_device_pixels_it_covers() {
        assert_eq!(side_px(24.0, 1.0), 24);
        assert_eq!(side_px(24.0, 2.0), 48);
        assert_eq!(side_px(28.0, 1.25), 35);
        assert_eq!(side_px(18.0, 1.5), 27);
        assert_eq!(side_px(10_000.0, 2.0), MAX_SIDE);
        assert_eq!(side_px(0.0, 2.0), 1);
        assert_eq!(side_px(f32::NAN, 2.0), 1);
    }

    #[test]
    fn a_picture_comes_out_exactly_the_side_asked() {
        let picture = RgbaImage::from_pixel(640, 480, Rgba([10, 20, 30, 255]));
        let frames = rendition(&png(&picture), 48).expect("a PNG makes a rendition");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].buffer().dimensions(), (48, 48));
    }

    #[test]
    fn a_damaged_picture_is_refused() {
        use yapp_picture_notes::Kind;
        use yapp_picture_notes::samples::{cut_off, moving_webp_with_notes, plain};
        for bad in [Kind::Gif, Kind::WebP].map(cut_off) {
            assert!(matches!(rendition(&bad, 8), Err(RenditionError::Damaged)));
            assert!(matches!(upright(&bad), Err(RenditionError::Damaged)));
        }
        for (good, frames) in [
            (plain(Kind::WebP), 1),
            (plain(Kind::Gif), 2),
            (&moving_webp_with_notes(), 2),
        ] {
            assert_eq!(rendition(good, 8).expect("shown").len(), frames);
            assert!(upright(good).is_ok());
        }
    }

    #[test]
    fn a_wide_picture_is_cropped_to_its_centre() {
        // Red bands on the left and right, blue in the middle square.
        let picture = RgbaImage::from_fn(300, 100, |x, _| {
            if (100..200).contains(&x) {
                Rgba([0, 0, 255, 255])
            } else {
                Rgba([255, 0, 0, 255])
            }
        });
        let frames = rendition(&png(&picture), 32).expect("a PNG makes a rendition");
        let out = frames[0].buffer();
        for pixel in [
            out.get_pixel(0, 0),
            out.get_pixel(31, 16),
            out.get_pixel(16, 31),
        ] {
            assert!(
                pixel[2] > 240 && pixel[0] < 15,
                "only the centre: {pixel:?}"
            );
        }
    }

    #[test]
    fn fine_detail_is_averaged_not_skipped() {
        // One-pixel black and white stripes: shrunk 40 times, a sampler that skips
        // pixels (what jagged avatars were) shows black or white; averaging shows grey.
        let picture = RgbaImage::from_fn(1920, 1920, |x, y| {
            if (x + y) % 2 == 0 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255, 255, 255, 255])
            }
        });
        let frames = rendition(&png(&picture), 48).expect("a PNG makes a rendition");
        for pixel in frames[0].buffer().pixels() {
            assert!(
                (100..=155).contains(&pixel[0]),
                "every pixel is grey, got {pixel:?}"
            );
        }
    }

    #[test]
    fn a_small_picture_is_enlarged_to_the_side() {
        let picture = RgbaImage::from_pixel(16, 16, Rgba([200, 100, 50, 255]));
        let frames = rendition(&png(&picture), 64).expect("a PNG makes a rendition");
        assert_eq!(frames[0].buffer().dimensions(), (64, 64));
    }

    #[test]
    fn an_animation_keeps_its_frames_and_timing() {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            let delay = Delay::from_numer_denom_ms(80, 1);
            let frames = [Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255])]
                .into_iter()
                .map(|color| Frame::from_parts(RgbaImage::from_pixel(40, 40, color), 0, 0, delay));
            encoder.encode_frames(frames).expect("encoding a test GIF");
        }
        let frames = rendition(&bytes, 20).expect("a GIF makes a rendition");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].delay().numer_denom_ms(), (80, 1));
        assert_eq!(frames[1].buffer().dimensions(), (20, 20));
        assert!(
            frames[1].buffer().get_pixel(10, 10)[2] > 200,
            "second frame is blue"
        );
    }

    #[test]
    fn a_picture_wider_than_the_limit_is_refused() {
        let picture = RgbaImage::from_pixel(MAX_SOURCE_SIDE + 1, 1, Rgba([0, 0, 0, 255]));
        assert!(matches!(
            rendition(&png(&picture), 48),
            Err(RenditionError::Decode(_))
        ));
    }

    /// A PNG whose header claims `width`×`height` (its pixel data is a 1×1 picture's:
    /// nothing past the header may be decoded).
    pub(crate) fn png_claiming(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = png(&RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, 255])));
        // Signature (8), IHDR length (4) and type (4), then width and height.
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = crc32(&bytes[12..29]);
        bytes[29..33].copy_from_slice(&crc.to_be_bytes());
        bytes
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffff_u32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn a_picture_over_the_pixel_budget_is_refused_from_its_header() {
        // 6000×6000 is within the side limit but 36 megapixels: refused before decoding.
        assert!(matches!(
            rendition(&png_claiming(6000, 6000), 48),
            Err(RenditionError::TooLarge(6000, 6000))
        ));
        // Just under the budget gets as far as decoding (and fails on the fake data).
        assert!(matches!(
            rendition(&png_claiming(5000, 5000), 48),
            Err(RenditionError::Decode(_))
        ));
    }

    #[test]
    fn a_big_animation_keeps_fewer_frames() {
        assert_eq!(frames_allowed(128, 128), MAX_FRAMES);
        assert_eq!(frames_allowed(1000, 1000), 64);
        assert_eq!(frames_allowed(5000, 5000), 2);
        assert_eq!(frames_allowed(0, 100), 0);
        for (w, h) in [(64, 64), (800, 600), (4000, 4000), (8192, 3051)] {
            let total = frames_allowed(w, h) as u64 * u64::from(w) * u64::from(h);
            assert!(
                total <= MAX_ANIMATION_PIXELS,
                "{w}×{h} decodes {total} pixels"
            );
        }
    }

    #[test]
    fn other_formats_and_junk_are_refused() {
        let mut bmp = Vec::new();
        RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]))
            .write_to(&mut Cursor::new(&mut bmp), ImageFormat::Bmp)
            .expect("encoding a test BMP");
        assert!(matches!(
            rendition(&bmp, 48),
            Err(RenditionError::Unsupported)
        ));
        assert!(matches!(
            rendition(b"not a picture", 48),
            Err(RenditionError::Unsupported)
        ));
        let mut truncated = png(&RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 255])));
        truncated.truncate(40);
        assert!(rendition(&truncated, 48).is_err());
    }
}
