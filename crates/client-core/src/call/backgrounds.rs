//! Camera backgrounds as pictures: the built-in ones drawn by code in the app's palette
//! (`apps/desktop-gpui/src/theme/palette.rs`), and your own imported once and kept as
//! our own re-encoded copy (camera plan, "Backgrounds").
//!
//! An imported file is data from anywhere: its size is checked before it's read, its
//! dimensions before it's decoded, and the decoder's own limits are set as well. It's
//! decoded by the `image` crate the desktop already uses for pictures, turned the way
//! its EXIF says, cropped to fill 1280×720 and written as PNG. Only those pixels are
//! ever used; the original's name, path and metadata aren't kept.

use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use yapp_picture_size::NotShown;

use super::effects::{BACKGROUND_SIZE, BackgroundPicture, BuiltinBackground};

/// The largest file imported.
pub const MAX_BACKGROUND_BYTES: u64 = 20 * 1024 * 1024;
/// The largest side of a picture imported, in pixels.
pub const MAX_BACKGROUND_SIDE: u32 = 8192;

/// The most memory a picture's pixels may take: the largest side twice, in four bytes a
/// pixel, and some to work in.
const DECODED_BYTES: u64 = 300 * 1024 * 1024;
/// The same for what comes before them in the file, which is at most as large as the file
/// unless it's packed.
const OPENED_BYTES: u64 = 32 * 1024 * 1024;

/// Why a picture can't be your background.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BackgroundError {
    #[error("that file is over 20 MB")]
    TooBig,
    #[error("that picture is over 8192 pixels on a side")]
    TooManyPixels,
    #[error("that picture takes too much memory to open. Try a smaller one")]
    TooMuchMemory,
    #[error("YAPP can't read this kind of picture. Try a JPEG or PNG")]
    OtherKind,
    /// Cut short, or not what its checksums say.
    #[error("that picture is damaged")]
    Damaged,
    #[error("that file isn't there any more")]
    Gone,
    #[error("YAPP couldn't open that file")]
    NotOpened,
    #[error("you have six pictures already: remove one first")]
    TooMany,
    #[error("YAPP couldn't keep that picture. Check that there's room on your disk")]
    NotKept,
}

// What the system and the decoder say of it is for the log.
impl BackgroundError {
    fn of_file(error: &std::io::Error) -> Self {
        tracing::info!(%error, "couldn't read a background");
        match error.kind() {
            std::io::ErrorKind::NotFound => Self::Gone,
            _ => Self::NotOpened,
        }
    }

    fn of_picture(error: &image::ImageError) -> Self {
        tracing::info!(%error, "a background isn't a picture that can be used");
        match error {
            image::ImageError::Unsupported(_) => Self::OtherKind,
            image::ImageError::Limits(_) => Self::TooMuchMemory,
            _ => Self::Damaged,
        }
    }

    pub(super) fn not_kept(error: &dyn std::fmt::Display) -> Self {
        tracing::warn!(%error, "couldn't keep a background");
        Self::NotKept
    }
}

/// The picture at `from`, made ready to [`keep`].
pub(crate) fn import(from: &Path) -> Result<Vec<u8>, BackgroundError> {
    let unreadable = |e: std::io::Error| BackgroundError::of_file(&e);
    // Asked of its path: Windows opens no folder.
    if fs::metadata(from).map_err(unreadable)?.is_dir() {
        return Err(BackgroundError::OtherKind);
    }
    let file = fs::File::open(from).map_err(unreadable)?;
    if file.metadata().map_err(unreadable)?.len() > MAX_BACKGROUND_BYTES {
        return Err(BackgroundError::TooBig);
    }
    let mut bytes = Vec::new();
    // Read one past the limit: a file that grew since it was looked at is still caught.
    file.take(MAX_BACKGROUND_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    let picture = prepare(&bytes)?;
    let mut png = Vec::new();
    DynamicImage::ImageRgb8(picture)
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| BackgroundError::not_kept(&e))?;
    Ok(png)
}

/// A file's bytes as a 1280×720 picture, cropped to fill.
fn prepare(bytes: &[u8]) -> Result<image::RgbImage, BackgroundError> {
    let unreadable = |e: image::ImageError| BackgroundError::of_picture(&e);
    if bytes.len() as u64 > MAX_BACKGROUND_BYTES {
        return Err(BackgroundError::TooBig);
    }
    let mut decoder = open(bytes).map_err(unreadable)?;
    let (width, height) = decoder.dimensions();
    if width > MAX_BACKGROUND_SIDE || height > MAX_BACKGROUND_SIDE {
        return Err(BackgroundError::TooManyPixels);
    }
    if decoder.total_bytes() > DECODED_BYTES {
        return Err(BackgroundError::TooMuchMemory);
    }
    if yapp_picture_size::measure(bytes) == Err(NotShown::Damaged) {
        return Err(BackgroundError::Damaged);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_BACKGROUND_SIDE);
    limits.max_image_height = Some(MAX_BACKGROUND_SIDE);
    limits.max_alloc = Some(DECODED_BYTES);
    decoder.set_limits(limits).map_err(unreadable)?;
    let orientation = decoder.orientation().map_err(unreadable)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    picture.apply_orientation(orientation);
    Ok(fill(&picture, BACKGROUND_SIZE).to_rgb8())
}

/// `bytes` opened, its pixels not read yet. A PNG's colour profile is unpacked here, and one
/// that gets larger than [`OPENED_BYTES`] is left out: we don't use it.
fn open(bytes: &[u8]) -> image::ImageResult<impl ImageDecoder> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(OPENED_BYTES);
    reader.limits(limits);
    reader.into_decoder()
}

/// `picture` cropped from its middle to the shape of `size`, then scaled to it. Cropped
/// first, so a long thin picture never becomes a huge one on the way.
fn fill(picture: &DynamicImage, (w, h): (u32, u32)) -> DynamicImage {
    let (pw, ph) = (picture.width(), picture.height());
    if (pw, ph) == (w, h) {
        return picture.clone();
    }
    let scale = f64::max(f64::from(w) / f64::from(pw), f64::from(h) / f64::from(ph));
    let cw = ((f64::from(w) / scale).round() as u32).clamp(1, pw);
    let ch = ((f64::from(h) / scale).round() as u32).clamp(1, ph);
    picture
        .crop_imm((pw - cw) / 2, (ph - ch) / 2, cw, ch)
        .resize_exact(w, h, FilterType::Triangle)
}

/// Writes `bytes` to `path` whole or not at all.
pub(crate) fn keep(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension(format!("part-{}", fastrand::u64(..)));
    fs::write(&partial, bytes)?;
    fs::rename(&partial, path)
}

/// Your kept background, cropped to fill `size`, if there is one that can be read.
pub(crate) fn thumbnail(path: &Path, size: (u32, u32)) -> Option<BackgroundPicture> {
    let kept = image::RgbImage::from_raw(
        BACKGROUND_SIZE.0,
        BACKGROUND_SIZE.1,
        path.exists()
            .then(|| load(path).ok())
            .flatten()?
            .rgb()
            .to_vec(),
    )?;
    let small = fill(&DynamicImage::ImageRgb8(kept), size).to_rgb8();
    BackgroundPicture::new(small.width(), small.height(), small.into_raw())
}

/// Your kept background.
pub(crate) fn load(path: &Path) -> Result<BackgroundPicture, BackgroundError> {
    let bytes = fs::read(path).map_err(|e| BackgroundError::of_file(&e))?;
    // Ours, but read like any file: the same checks.
    let picture = prepare(&bytes)?;
    let (w, h) = picture.dimensions();
    BackgroundPicture::new(w, h, picture.into_raw()).ok_or(BackgroundError::Damaged)
}

/// A small picture of `builtin`, `width`×`height`, for choosing it by.
pub fn background_thumbnail(
    builtin: BuiltinBackground,
    width: u32,
    height: u32,
) -> BackgroundPicture {
    paint(builtin, width.max(1), height.max(1))
}

/// An sRGB colour from the palette.
#[derive(Clone, Copy)]
struct Rgb(f32, f32, f32);

const fn hex(c: u32) -> Rgb {
    Rgb(
        ((c >> 16) & 0xff) as f32,
        ((c >> 8) & 0xff) as f32,
        (c & 0xff) as f32,
    )
}

/// A soft disc of light: its centre and radius as fractions of the height (x of the
/// width), its colour and how strongly it shows at the centre.
struct Glow {
    x: f32,
    y: f32,
    radius: f32,
    colour: Rgb,
    strength: f32,
}

/// A background: a gradient from `from` (top left) to `to` (bottom right), along
/// `slant` (0 straight down, 1 diagonal), with glows over it.
struct Design {
    from: Rgb,
    to: Rgb,
    slant: f32,
    glows: [Glow; 2],
}

fn design(builtin: BuiltinBackground) -> Design {
    match builtin {
        BuiltinBackground::Dusk => Design {
            from: hex(0x111214),
            to: hex(0x4357c9),
            slant: 0.3,
            glows: [
                Glow {
                    x: 0.78,
                    y: 0.28,
                    radius: 0.42,
                    colour: hex(0x6d83f2),
                    strength: 0.45,
                },
                Glow {
                    x: 0.18,
                    y: 0.82,
                    radius: 0.55,
                    colour: hex(0x9aa8f8),
                    strength: 0.22,
                },
            ],
        },
        BuiltinBackground::Mist => Design {
            from: hex(0xfbfbfc),
            to: hex(0xe6e6e9),
            slant: 0.6,
            glows: [
                Glow {
                    x: 0.82,
                    y: 0.22,
                    radius: 0.6,
                    colour: hex(0x9aa8f8),
                    strength: 0.25,
                },
                Glow {
                    x: 0.12,
                    y: 0.9,
                    radius: 0.5,
                    colour: hex(0xf0f0f2),
                    strength: 0.8,
                },
            ],
        },
        BuiltinBackground::Meadow => Design {
            from: hex(0x0d0e10),
            to: hex(0x1a7a50),
            slant: 0.1,
            glows: [
                Glow {
                    x: 0.25,
                    y: 1.05,
                    radius: 0.7,
                    colour: hex(0x3fb27f),
                    strength: 0.5,
                },
                Glow {
                    x: 0.85,
                    y: 1.2,
                    radius: 0.8,
                    colour: hex(0x1a7a50),
                    strength: 0.6,
                },
            ],
        },
        BuiltinBackground::Ember => Design {
            from: hex(0x8f5d00),
            to: hex(0xc03530),
            slant: 0.8,
            glows: [
                Glow {
                    x: 0.2,
                    y: 0.25,
                    radius: 0.5,
                    colour: hex(0xe0a84a),
                    strength: 0.5,
                },
                Glow {
                    x: 0.9,
                    y: 0.9,
                    radius: 0.45,
                    colour: hex(0x111214),
                    strength: 0.35,
                },
            ],
        },
    }
}

/// A built-in background at [`BACKGROUND_SIZE`].
pub(crate) fn draw(builtin: BuiltinBackground) -> BackgroundPicture {
    let (w, h) = BACKGROUND_SIZE;
    paint(builtin, w, h)
}

/// `builtin`, `w`×`h`.
fn paint(builtin: BuiltinBackground, w: u32, h: u32) -> BackgroundPicture {
    let Design {
        from,
        to,
        slant,
        glows,
    } = design(builtin);
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    // A little fixed noise, so the gradients don't band once encoded.
    let mut state = 0x9e37_79b9_u32;
    for py in 0..h {
        let y = py as f32 / h as f32;
        for px in 0..w {
            let x = px as f32 / w as f32;
            let t = ((1.0 - slant) * y + slant * (x + y) / 2.0).clamp(0.0, 1.0);
            // Smooth at both ends.
            let t = t * t * (3.0 - 2.0 * t);
            let mut c = [
                from.0 + (to.0 - from.0) * t,
                from.1 + (to.1 - from.1) * t,
                from.2 + (to.2 - from.2) * t,
            ];
            for g in &glows {
                // Distance in heights, so a glow is round on a wide picture.
                let dx = (x - g.x) * w as f32 / h as f32;
                let d = (dx * dx + (y - g.y) * (y - g.y)).sqrt() / g.radius;
                if d < 1.0 {
                    let a = g.strength * (1.0 - d * d) * (1.0 - d * d);
                    c[0] += (g.colour.0 - c[0]) * a;
                    c[1] += (g.colour.1 - c[1]) * a;
                    c[2] += (g.colour.2 - c[2]) * a;
                }
            }
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let dither = (state & 0xff) as f32 / 255.0 - 0.5;
            rgb.extend(c.map(|v| (v + dither).round().clamp(0.0, 255.0) as u8));
        }
    }
    BackgroundPicture::new(w, h, rgb).unwrap_or_else(|| unreachable!("drawn at its size"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let picture = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        });
        let mut bytes = Vec::new();
        DynamicImage::ImageRgb8(picture)
            .write_to(&mut Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }

    #[test]
    fn a_picture_is_cropped_to_fill_1280_by_720_and_kept_as_png() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("me.png"), dir.path().join("kept.png"));
        // Square: the top and bottom are cropped.
        fs::write(&from, encoded(400, 400, ImageFormat::Png)).unwrap();
        keep(&to, &import(&from).unwrap()).unwrap();
        let kept = load(&to).unwrap();
        assert_eq!((kept.width(), kept.height()), BACKGROUND_SIZE);
        let reread = image::load_from_memory_with_format(&fs::read(&to).unwrap(), ImageFormat::Png);
        assert!(reread.is_ok(), "our own PNG");
    }

    #[test]
    fn a_file_over_20_mb_is_refused_before_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("big.png");
        let file = fs::File::create(&from).unwrap();
        file.set_len(MAX_BACKGROUND_BYTES + 1).unwrap();
        assert_eq!(import(&from), Err(BackgroundError::TooBig));
        assert_eq!(
            prepare(&vec![0; MAX_BACKGROUND_BYTES as usize + 1]),
            Err(BackgroundError::TooBig)
        );
    }

    #[test]
    fn a_damaged_picture_is_refused() {
        use yapp_picture_notes::Kind;
        use yapp_picture_notes::samples::{cut_off, plain};
        for kind in [Kind::WebP, Kind::Gif] {
            assert_eq!(prepare(&cut_off(kind)), Err(BackgroundError::Damaged));
            assert!(prepare(plain(kind)).is_ok(), "{kind:?}");
        }
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let whole = encoded(400, 400, format);
            let header = prepare(&whole[..20]);
            assert_eq!(header, Err(BackgroundError::Damaged), "{format:?}");
        }
        let mut png = encoded(400, 400, ImageFormat::Png);
        let middle = png.len() / 2;
        assert_eq!(prepare(&png[..middle]), Err(BackgroundError::Damaged));
        png[middle] ^= 0xff;
        assert_eq!(prepare(&png), Err(BackgroundError::Damaged), "a checksum");
    }

    #[test]
    fn a_picture_over_8192_pixels_a_side_is_refused_before_it_is_decoded() {
        // A tiny file that says it is 9000 pixels wide: refused from its header.
        let wide = encoded(9000, 1, ImageFormat::Png);
        assert_eq!(prepare(&wide), Err(BackgroundError::TooManyPixels));
        let tall = encoded(1, 8193, ImageFormat::Png);
        assert_eq!(prepare(&tall), Err(BackgroundError::TooManyPixels));
        assert!(
            prepare(&encoded(8192, 2, ImageFormat::Png)).is_ok(),
            "8192 is fine"
        );
    }

    /// A small file can hold a colour profile that unpacks to gigabytes.
    #[test]
    fn a_colour_profile_that_unpacks_to_too_much_is_left_out() {
        use image::codecs::png::PngEncoder;
        use image::{ExtendedColorType, ImageEncoder};
        let with_profile = |size: usize| {
            let mut bytes = Vec::new();
            let mut encoder = PngEncoder::new(&mut bytes);
            encoder.set_icc_profile(vec![0; size]).unwrap();
            let encoded = encoder.write_image(&[90; 4 * 4 * 3], 4, 4, ExtendedColorType::Rgb8);
            encoded.unwrap();
            bytes
        };
        let small = with_profile(500);
        assert!(open(&small).unwrap().icc_profile().unwrap().is_some());
        let packed = with_profile(OPENED_BYTES as usize + 1);
        assert!(packed.len() < 1024 * 1024, "{} bytes", packed.len());
        assert_eq!(open(&packed).unwrap().icc_profile().unwrap(), None);
        assert!(prepare(&packed).is_ok(), "the picture itself is fine");
    }

    #[test]
    fn a_picture_that_takes_too_much_memory_is_refused_before_it_is_decoded() {
        use yapp_picture_notes::samples::png_chunk;
        // Two bytes a colour, 8192 by 8192: half a gigabyte, says its header.
        let side = MAX_BACKGROUND_SIDE.to_be_bytes();
        let header = [&side[..], &side, &[16, 6, 0, 0, 0]].concat();
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend(png_chunk(b"IHDR", &header));
        bytes.extend(png_chunk(b"IDAT", &[]));
        bytes.extend(png_chunk(b"IEND", &[]));
        assert_eq!(prepare(&bytes), Err(BackgroundError::TooMuchMemory));
    }

    #[test]
    fn something_that_is_not_a_picture_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic";
        for bytes in [&b"not a picture at all"[..], heic, b""] {
            let from = dir.path().join("notes.png");
            fs::write(&from, bytes).unwrap();
            assert_eq!(import(&from), Err(BackgroundError::OtherKind));
        }
        assert_eq!(import(dir.path()), Err(BackgroundError::OtherKind));
        let gone = import(&dir.path().join("gone.png"));
        assert_eq!(gone, Err(BackgroundError::Gone));
    }

    #[test]
    fn the_built_in_backgrounds_are_full_size_and_each_its_own() {
        let drawn: Vec<_> = BuiltinBackground::ALL.map(draw).into_iter().collect();
        for (i, picture) in drawn.iter().enumerate() {
            assert_eq!((picture.width(), picture.height()), BACKGROUND_SIZE);
            for other in &drawn[i + 1..] {
                assert_ne!(picture, other);
            }
        }
    }

    #[test]
    fn cropping_keeps_the_middle_and_a_long_thin_picture_stays_small_on_the_way() {
        // Left half black, right half white, 4:1: the middle 16:9 is half and half.
        let wide = image::RgbImage::from_fn(400, 100, |x, _| {
            image::Rgb([if x < 200 { 0 } else { 255 }; 3])
        });
        let filled = fill(&DynamicImage::ImageRgb8(wide), (32, 18)).to_rgb8();
        assert_eq!(filled.dimensions(), (32, 18));
        assert_eq!(filled.get_pixel(2, 9).0, [0; 3]);
        assert_eq!(filled.get_pixel(29, 9).0, [255; 3]);
        let thin = DynamicImage::ImageRgb8(image::RgbImage::new(8192, 2));
        assert_eq!(fill(&thin, BACKGROUND_SIZE).width(), 1280);
    }

    /// Where it was taken, with what, and whatever else its file says.
    #[test]
    fn nothing_a_picture_says_about_itself_is_kept() {
        use yapp_picture_notes::Kind;
        use yapp_picture_notes::samples::{PLACE, PROFILE, with_notes};
        let dir = tempfile::tempdir().unwrap();
        let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
        for kind in [Kind::Jpeg, Kind::Png, Kind::WebP, Kind::Gif] {
            let from = dir.path().join("taken");
            let theirs = with_notes(kind);
            assert!(has(&theirs, PLACE.as_bytes()), "{kind:?}");
            fs::write(&from, theirs).unwrap();
            let kept = import(&from).unwrap();
            assert!(!has(&kept, PLACE.as_bytes()), "{kind:?}");
            assert!(!has(&kept, PROFILE) && !has(&kept, b"eXIf"), "{kind:?}");
        }
    }
}
