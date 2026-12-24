//! A picture made ready for a workspace's look: its middle, at exactly the size it's kept
//! at, as a new small file. Whatever else was in the picked one (where and when it was
//! taken, more frames, what's outside the middle) stays on this computer.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::RenderImage;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, Frame, ImageError, ImageFormat, Rgba, RgbaImage};
use yapp_domain::{
    BANNER_HEIGHT, BANNER_WIDTH, ICON_SIDE, MAX_BANNER_BYTES, MAX_ICON_BYTES, ProfileColour,
};
use yapp_rendition::RenditionError;

use super::picked::in_words;
use super::{DECODES, Paint, render_image};
use crate::attachments::not_for_the_web;
use crate::role_look::COLOURS;

/// The largest file taken.
pub const MAX_PICKED_BYTES: u64 = 20 * 1024 * 1024;

/// How well a photo is kept.
const JPEG_QUALITY: u8 = 90;

/// How colourful a pixel is, 0 to 1, before it counts for one of the bright colours; and how
/// much one below that counts for grey.
const COLOURFUL: f32 = 0.15;
const GREY_COUNTS: f32 = 0.08;

/// What a picture is for: its size, and how large its file may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CutFor {
    pub width: u32,
    pub height: u32,
    pub max_bytes: u64,
}

impl CutFor {
    pub const ICON: CutFor = CutFor {
        width: ICON_SIDE,
        height: ICON_SIDE,
        max_bytes: MAX_ICON_BYTES,
    };
    pub const BANNER: CutFor = CutFor {
        width: BANNER_WIDTH,
        height: BANNER_HEIGHT,
        max_bytes: MAX_BANNER_BYTES,
    };
}

/// A picture ready to send, and to show until it's there.
#[derive(Clone, Debug)]
pub struct Cut {
    /// A new PNG or JPEG.
    pub file: Vec<u8>,
    pub picture: Arc<RenderImage>,
    /// The one of the eight colours that's most like it.
    pub colour: ProfileColour,
}

/// The file at `path` cut for `what`, or why it can't be, in words. Off the UI thread.
pub async fn cut_file(path: PathBuf, what: CutFor) -> Result<Cut, String> {
    let read = tokio::task::spawn_blocking(move || picked(&path)).await;
    let bytes = read.unwrap_or_else(|e| Err(format!("That file can't be read: {e}")))?;
    cut(move || yapp_rendition::upright(&bytes), what).await
}

/// [`cut_file`], for a pasted picture. Some apps put only formats there that aren't taken as
/// a file.
pub async fn cut_pasted(image: gpui::Image, what: CutFor) -> Result<Cut, String> {
    let open = move || match not_for_the_web(image.format) {
        Some(format) => yapp_rendition::upright_as(&image.bytes, format),
        None => yapp_rendition::upright(&image.bytes),
    };
    cut(open, what).await
}

/// What's in the file at `path`, if it's one a picture could be in.
fn picked(path: &Path) -> Result<Vec<u8>, String> {
    let unread = |e: std::io::Error| format!("That file can't be read: {e}");
    if !std::fs::metadata(path).map_err(unread)?.is_file() {
        return Err("That isn't a file. Pick a PNG, JPEG, GIF or WebP picture.".to_owned());
    }
    let file = std::fs::File::open(path).map_err(unread)?;
    let all = at_most(file, MAX_PICKED_BYTES).map_err(unread)?;
    all.ok_or_else(|| "That file is over 20 MB. Pick a smaller one.".to_owned())
}

/// All there is to read, or `None` if that's over `most` bytes, of which no more than one
/// too many is read.
fn at_most(from: impl Read, most: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut all = Vec::new();
    from.take(most + 1).read_to_end(&mut all)?;
    Ok((all.len() as u64 <= most).then_some(all))
}

/// The picture `open` opens, cut for `what`. Off the UI thread.
async fn cut(
    open: impl FnOnce() -> Result<RgbaImage, RenditionError> + Send + 'static,
    what: CutFor,
) -> Result<Cut, String> {
    let gone = |e: String| format!("That picture can't be opened: {e}");
    // Held while decoding; the semaphore is never closed.
    let turn = DECODES.acquire().await;
    let _turn = turn.map_err(|e| gone(e.to_string()))?;
    let made = tokio::task::spawn_blocking(move || {
        let picture = open().map_err(|e| in_words(&e))?;
        made(&picture, what)
    });
    made.await.unwrap_or_else(|e| Err(gone(e.to_string())))
}

fn made(picture: &RgbaImage, what: CutFor) -> Result<Cut, String> {
    let (width, height) = picture.dimensions();
    if width == 0 || height == 0 {
        return Err(in_words(&RenditionError::Empty));
    }
    let size = (what.width, what.height);
    let picture = yapp_rendition::centre(picture, middle((width, height), size), size);
    let file = as_file(&picture).map_err(|e| format!("That picture can't be kept: {e}"))?;
    if file.len() as u64 > what.max_bytes {
        return Err("That picture has too much in it to be made small. Pick another.".to_owned());
    }
    Ok(Cut {
        colour: colour_of(&picture),
        picture: Arc::new(render_image(vec![Frame::new(picture)])),
        file,
    })
}

/// The largest part of a picture `whole` big with the proportions of `size`.
pub(super) fn middle(whole: (u32, u32), size: (u32, u32)) -> (u32, u32) {
    let scale = |length: u32, by: u32, of: u32| {
        let part = u64::from(length) * u64::from(by) / u64::from(of.max(1));
        u32::try_from(part).unwrap_or(u32::MAX).max(1)
    };
    let height = scale(whole.0, size.1, size.0);
    match height <= whole.1 {
        true => (whole.0, height),
        false => (scale(whole.1, size.0, size.1), whole.1),
    }
}

/// `picture` as a PNG, or as a JPEG if that's smaller and nothing in it is see-through.
fn as_file(picture: &RgbaImage) -> Result<Vec<u8>, ImageError> {
    let whole = DynamicImage::ImageRgba8(picture.clone());
    let png = |picture: &DynamicImage| {
        let mut file = Cursor::new(Vec::new());
        picture.write_to(&mut file, ImageFormat::Png)?;
        Ok(file.into_inner())
    };
    if picture.pixels().any(|p| p.0[3] < u8::MAX) {
        return png(&whole);
    }
    let solid = DynamicImage::ImageRgb8(whole.into_rgb8());
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY).encode_image(&solid)?;
    let png = png(&solid)?;
    Ok(if jpeg.len() < png.len() { jpeg } else { png })
}

/// The one of the eight colours most of `picture` is like. Slate is for one with hardly any
/// colour.
fn colour_of(picture: &RgbaImage) -> ProfileColour {
    let mut votes = [0.0_f32; COLOURS.len()];
    for pixel in picture.pixels() {
        let (at, weight) = vote(pixel);
        votes[at] += weight;
    }
    let most = (0..votes.len()).max_by(|a, b| votes[*a].total_cmp(&votes[*b]));
    COLOURS[most.unwrap_or_default()]
}

/// Which of [`COLOURS`] `pixel` is for, and how much it counts.
fn vote(pixel: &Rgba<u8>) -> (usize, f32) {
    let [red, green, blue, solid] = pixel.0.map(|part| f32::from(part) / 255.0);
    let colour: gpui::Hsla = gpui::Rgba {
        r: red,
        g: green,
        b: blue,
        a: 1.0,
    }
    .into();
    let most = red.max(green).max(blue);
    let colourful = most - red.min(green).min(blue);
    let is_grey = |colour: &ProfileColour| *colour == ProfileColour::Slate;
    if colourful < COLOURFUL {
        let slate = COLOURS.iter().position(is_grey).unwrap_or_default();
        return (slate, GREY_COUNTS * solid);
    }
    let far = |i: usize| {
        let hue = Paint::chosen(Some(COLOURS[i])).map_or(0.0, |paint| paint.hue);
        let apart = (hue - colour.h).abs();
        apart.min(1.0 - apart)
    };
    let nearest = (0..COLOURS.len())
        .filter(|i| !is_grey(&COLOURS[*i]))
        .min_by(|a, b| far(*a).total_cmp(&far(*b)));
    (nearest.unwrap_or_default(), colourful * solid)
}

#[cfg(test)]
pub(crate) mod tests {
    use yapp_picture_notes::samples::with_notes;
    use yapp_picture_notes::{Kind, without_notes};
    use yapp_rendition::samples::{png, png_claiming};

    use super::*;

    fn block_on<T>(what: impl Future<Output = T>) -> T {
        let rt = tokio::runtime::Builder::new_current_thread().build();
        rt.expect("a runtime").block_on(what)
    }

    fn icon(bytes: Vec<u8>) -> Result<Cut, String> {
        block_on(cut(move || yapp_rendition::upright(&bytes), CutFor::ICON))
    }

    /// A picture `width` by `height`: one colour, with stripes of another at both ends.
    fn striped(width: u32, height: u32, middle: [u8; 4], ends: [u8; 4]) -> Vec<u8> {
        let edge = (width - height) / 2;
        png(&RgbaImage::from_fn(width, height, |x, _| {
            Rgba(match (edge..width - edge).contains(&x) {
                true => middle,
                false => ends,
            })
        }))
    }

    #[test]
    fn the_middle_is_kept_at_the_size_of_an_icon() {
        let wide = striped(900, 300, [200, 30, 110, 255], [0, 255, 0, 255]);
        let cut = icon(wide).expect("cut");
        let kept = image::load_from_memory(&cut.file)
            .expect("a picture")
            .into_rgb8();
        assert_eq!(kept.dimensions(), (ICON_SIDE, ICON_SIDE));
        let green = kept.pixels().filter(|p| p.0[1] > 150).count();
        assert!(green < 1024, "the ends are gone: {green}");
        assert_eq!(cut.colour, ProfileColour::Rose);
        assert!(cut.file.len() as u64 <= MAX_ICON_BYTES);
    }

    #[test]
    fn a_small_or_a_tall_one_is_made_to_fit_too() {
        for (width, height) in [(20, 30), (1, 1), (300, 4000)] {
            let one = png(&RgbaImage::from_pixel(width, height, Rgba([9, 9, 9, 255])));
            let kept = icon(one).expect("cut");
            let kept = image::load_from_memory(&kept.file).expect("a picture");
            assert_eq!((kept.width(), kept.height()), (ICON_SIDE, ICON_SIDE));
        }
    }

    #[test]
    fn nothing_hidden_goes_along() {
        for kind in [Kind::Jpeg, Kind::Png, Kind::WebP] {
            let photo = with_notes(kind);
            assert!(matches!(without_notes(&photo), Ok(Some(_))), "{kind:?}");
            let cut = icon(photo).expect("cut");
            assert_eq!(without_notes(&cut.file), Ok(None), "{kind:?}");
        }
    }

    #[test]
    fn a_logo_on_nothing_stays_see_through() {
        let logo = png(&RgbaImage::from_fn(64, 64, |x, _| {
            Rgba([20, 90, 200, if x < 32 { 255 } else { 0 }])
        }));
        let cut = icon(logo).expect("cut");
        let kept = image::load_from_memory(&cut.file)
            .expect("a picture")
            .into_rgba8();
        assert_eq!(kept.get_pixel(250, 100).0[3], 0);
        assert_eq!(cut.colour, ProfileColour::Blue);
    }

    /// The worst there is: noise in every pixel.
    #[test]
    fn a_photo_full_of_detail_is_still_a_small_file() {
        let mut seed = 7_u32;
        let noise = RgbaImage::from_fn(ICON_SIDE, ICON_SIDE, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [red, green, blue, _] = seed.to_be_bytes();
            Rgba([red, green, blue, 255])
        });
        let cut = icon(png(&noise)).expect("cut");
        assert!(cut.file.len() as u64 <= MAX_ICON_BYTES);
    }

    #[test]
    fn each_of_the_eight_finds_itself_and_grey_is_slate() {
        for colour in COLOURS {
            let fill = Paint::chosen(Some(colour)).expect("one of them").fill();
            let fill = gpui::Rgba::from(fill);
            let part = |p: f32| (p * 255.0).round() as u8;
            let one = Rgba([part(fill.r), part(fill.g), part(fill.b), 255]);
            assert_eq!(colour_of(&RgbaImage::from_pixel(8, 8, one)), colour);
        }
        for grey in [0, 128, 255] {
            let one = RgbaImage::from_pixel(8, 8, Rgba([grey, grey, grey, 255]));
            assert_eq!(colour_of(&one), ProfileColour::Slate);
        }
    }

    #[test]
    fn what_isnt_a_picture_is_refused_in_words() {
        let said = icon(b"a shopping list".to_vec()).expect_err("refused");
        assert!(said.contains("PNG, JPEG, GIF or WebP"), "{said}");
        let said = icon(png_claiming(6000, 6000)).expect_err("refused");
        assert!(said.contains("too large"), "{said}");
        let said = icon(png_claiming(300, 200)).expect_err("refused");
        assert!(said.contains("damaged"), "{said}");

        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("long.png");
        let file = std::fs::File::create(&path).expect("made");
        file.set_len(MAX_PICKED_BYTES + 1).expect("made long");
        let said = block_on(cut_file(path, CutFor::ICON)).expect_err("refused");
        assert!(said.contains("20 MB"), "{said}");
        let gone = block_on(cut_file(dir.path().join("gone.png"), CutFor::ICON));
        assert!(gone.expect_err("refused").contains("can't be read"));

        let folder = block_on(cut_file(dir.path().to_owned(), CutFor::ICON));
        assert!(folder.expect_err("refused").contains("isn't a file"));
        #[cfg(unix)]
        {
            let device = block_on(cut_file("/dev/null".into(), CutFor::ICON));
            assert!(device.expect_err("refused").contains("isn't a file"));
        }
    }

    #[test]
    fn a_file_that_grows_is_read_no_further_than_the_limit() {
        let read = |most| at_most(std::io::repeat(7).take(10), most).expect("read");
        assert_eq!(read(10).map(|all| all.len()), Some(10));
        assert_eq!(read(9), None);
        assert_eq!(at_most(std::io::repeat(7), 9).expect("ends"), None);
    }

    /// As Windows puts a copied picture on the clipboard.
    #[test]
    fn a_pasted_bitmap_is_taken_but_not_one_that_says_it_is_huge() {
        let picture = RgbaImage::from_pixel(8, 8, Rgba([20, 90, 200, 255]));
        let mut file = Cursor::new(Vec::new());
        let solid = DynamicImage::ImageRgba8(picture).into_rgb8();
        solid
            .write_to(&mut file, ImageFormat::Bmp)
            .expect("a bitmap");
        let mut bitmap = file.into_inner();
        let paste = |bytes: &[u8]| {
            let image = gpui::Image::from_bytes(gpui::ImageFormat::Bmp, bytes.to_vec());
            block_on(cut_pasted(image, CutFor::ICON))
        };
        assert_eq!(paste(&bitmap).expect("cut").colour, ProfileColour::Blue);
        // Its width and height, in the header.
        for at in [18, 22] {
            bitmap[at..at + 4].copy_from_slice(&6000_u32.to_le_bytes());
        }
        let said = paste(&bitmap).expect_err("refused");
        assert!(said.contains("36 megapixels"), "{said}");
    }
}
