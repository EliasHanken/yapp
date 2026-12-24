//! What a picture is measured as: pictures from real encoders, and made-up ones.

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use image::codecs::gif::GifEncoder;
use image::{Frame, ImageFormat, Rgb, RgbImage, RgbaImage};
use yapp_picture_notes::samples::{self, moving_webp_with_notes, plain, png_chunk, segment};
use yapp_picture_notes::samples::{webp, webp_chunk};
use yapp_picture_size::{
    Kind, MAX_FRAMES, MAX_PIXELS, NotShown, Picture, measure, measure_light, shown,
};

type Notes = yapp_picture_notes::Kind;

/// Width, height and frames.
fn measured(bytes: &[u8]) -> Option<(u32, u32, u64)> {
    let measured = measure(bytes).ok();
    measured.map(|p| (p.width, p.height, p.frames))
}

fn u24(n: u32) -> [u8; 3] {
    let [low, middle, high, _] = n.to_le_bytes();
    [low, middle, high]
}

/// Pixels that say they're this large.
fn lossy(width: u16, height: u16) -> Vec<u8> {
    let size = [width.to_le_bytes(), height.to_le_bytes()].concat();
    webp_chunk(
        b"VP8 ",
        &[&[0x10, 0, 0, 0x9D, 0x01, 0x2A], &size[..], &[0; 6]].concat(),
    )
}

fn lossless(width: u32, height: u32) -> Vec<u8> {
    let size = (width - 1) | (height - 1) << 14;
    webp_chunk(
        b"VP8L",
        &[&[0x2F], &size.to_le_bytes()[..], &[0; 4]].concat(),
    )
}

/// A WebP that says it's `width` by `height`, of these parts.
fn webp_of(width: u32, height: u32, parts: &[Vec<u8>]) -> Vec<u8> {
    let about = [&[0; 4], &u24(width - 1)[..], &u24(height - 1)].concat();
    webp(&[&[webp_chunk(b"VP8X", &about)], parts].concat())
}

/// A frame at `[x, y, width, height]`, of these parts.
fn frame([x, y, width, height]: [u32; 4], parts: &[Vec<u8>]) -> Vec<u8> {
    let place = [x / 2, y / 2, width - 1, height - 1].map(u24).concat();
    webp_chunk(b"ANMF", &[&place, &[0; 4][..], &parts.concat()].concat())
}

fn gif(canvas: [u16; 2], frames: &[[u16; 4]]) -> Vec<u8> {
    let numbers = |of: &[u16]| of.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
    let mut out = [b"GIF89a", &numbers(&canvas)[..], &[0x80, 0, 0]].concat();
    out.extend([0, 0, 0, 255, 255, 255]);
    out.extend(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01\0\0\0");
    for place in frames {
        out.extend([0x21, 0xF9, 4, 0, 10, 0, 0, 0, 0x2C]);
        out.extend(numbers(place));
        out.extend([0, 2, 2, 0x4C, 0x01, 0]);
    }
    out.push(0x3B);
    out
}

/// A PNG of these chunks after its first, which says 2 by 2.
fn png(chunks: &[Vec<u8>]) -> Vec<u8> {
    let first = png_chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0]);
    let end = png_chunk(b"IEND", &[]);
    [&b"\x89PNG\r\n\x1a\n"[..], &first, &chunks.concat(), &end].concat()
}

fn declares(frames: u32) -> Vec<u8> {
    png_chunk(b"acTL", &[frames.to_be_bytes(), [0; 4]].concat())
}

/// An APNG's frame: `[width, height, x, y]`.
fn png_frame(place: [u32; 4]) -> Vec<u8> {
    let place: Vec<u8> = place.iter().flat_map(|n| n.to_be_bytes()).collect();
    png_chunk(b"fcTL", &[&[0; 4], &place[..], &[0; 6]].concat())
}

fn jpeg(segments: &[Vec<u8>]) -> Vec<u8> {
    let scan = segment(0xDA, &[&[1, 1, 0, 0, 63, 0]]);
    [&[0xFF, 0xD8], &segments.concat()[..], &scan, &[0xFF, 0xD9]].concat()
}

fn jpeg_size(width: u16, height: u16) -> Vec<u8> {
    let (width, height) = (width.to_be_bytes(), height.to_be_bytes());
    segment(0xC2, &[&[8], &height, &width, &[1, 1, 0x11, 0]])
}

#[test]
fn pictures_from_real_encoders_are_measured() {
    let photo = RgbImage::from_fn(301, 77, |x, y| Rgb([x as u8, y as u8, (x * y) as u8]));
    for (format, kind) in [
        (ImageFormat::Jpeg, Kind::Jpeg),
        (ImageFormat::Png, Kind::Png),
        (ImageFormat::Gif, Kind::Gif),
        (ImageFormat::WebP, Kind::WebP),
    ] {
        let mut file = Cursor::new(Vec::new());
        photo.write_to(&mut file, format).unwrap();
        let expected = Picture {
            kind,
            width: 301,
            height: 77,
            frames: 1,
        };
        assert_eq!(measure(&file.get_ref()[..]), Ok(expected));
    }
    let mut moving = Vec::new();
    let frames = (0..5).map(|_| Frame::new(RgbaImage::new(31, 17)));
    GifEncoder::new(&mut moving).encode_frames(frames).unwrap();
    assert_eq!(measured(&moving), Some((31, 17, 5)));
}

#[test]
fn samples_are_measured_with_and_without_notes() {
    for kind in samples::KINDS {
        let frames = if kind == Notes::Gif { 2 } else { 1 };
        assert_eq!(measured(plain(kind)), Some((6, 4, frames)), "{kind:?}");
        let noted = samples::with_notes(kind);
        assert_eq!(measured(&noted), Some((6, 4, frames)), "{kind:?}");
    }
    assert_eq!(measured(&moving_webp_with_notes()), Some((6, 4, 2)));
    assert_eq!(measured(&samples::with_notes(Notes::Other)), None);
}

#[test]
fn a_webp_is_measured_in_either_way_of_coding() {
    assert_eq!(measured(&webp(&[lossy(300, 200)])), Some((300, 200, 1)));
    assert_eq!(measured(&webp(&[lossless(300, 200)])), Some((300, 200, 1)));
    // How it's scaled, in the two highest bits, isn't part of its size.
    let scaled = lossy(300 | 0x4000, 200 | 0x8000);
    assert_eq!(measured(&webp(&[scaled])), Some((300, 200, 1)));
}

#[test]
fn a_webps_frames_are_counted_and_stay_on_its_canvas() {
    let of = |frames: &[Vec<u8>]| measured(&webp_of(300, 200, frames));
    let alpha = || webp_chunk(b"ALPH", &[0; 9]);
    let part = [100, 50, 200, 150];
    let whole = || frame([0, 0, 300, 200], &[lossless(300, 200)]);
    assert_eq!(of(&[whole()]), Some((300, 200, 1)));
    let good = frame(part, &[alpha(), lossy(200, 150), webp_chunk(b"NOTE", &[1])]);
    assert_eq!(of(&[whole(), good]), Some((300, 200, 2)));
    let outside = frame([102, 50, 200, 150], &[lossy(200, 150)]);
    assert_eq!(of(&[whole(), outside]), None);
}

#[test]
fn a_gifs_frames_stay_on_its_canvas() {
    let of = |frames: &[[u16; 4]]| measured(&gif([2, 2], frames));
    assert_eq!(of(&[[0, 0, 2, 2]; 37]), Some((2, 2, 37)));
    assert_eq!(of(&[[1, 1, 1, 1]; 2]), Some((2, 2, 2)));
    assert_eq!(of(&[[0, 0, 2, 2], [0, 0, 60_000, 60_000]]), None);
    assert_eq!(of(&[[1, 0, 2, 2]]), None, "offset");
    assert_eq!(of(&[]), None, "no frames");
    assert_eq!(measured(&gif([0, 2], &[[0, 0, 0, 2]])), None, "empty");
}

#[test]
fn a_pngs_frames_stay_on_its_canvas_and_it_has_one_size() {
    let pixels = || png_chunk(b"IDAT", &[0; 8]);
    let note = || png_chunk(b"tEXt", &[b'x'; 300]);
    assert_eq!(measured(&png(&[note(), pixels()])), Some((2, 2, 1)));
    let moving = |place| png(&[declares(2), pixels(), png_frame(place)]);
    assert_eq!(measured(&moving([1, 1, 1, 1])), Some((2, 2, 2)));
    assert_eq!(measured(&moving([9000, 9000, 0, 0])), None);
    assert_eq!(measured(&moving([1, 1, u32::MAX, 0])), None);
    assert_eq!(
        measured(&png(&[declares(500), pixels()])),
        Some((2, 2, 500))
    );
    assert_eq!(measured(&png(&[declares(0), pixels()])), None);

    let again = png_chunk(b"IHDR", &[0, 0, 35, 40, 0, 0, 35, 40, 8, 6, 0, 0, 0]);
    assert_eq!(measured(&png(&[again, pixels()])), None);
    let (start, rest) = plain(Notes::Png).split_at(8);
    let first = png_chunk(b"abCd", &[0, 0, 0, 1, 0, 0, 0, 1]);
    assert_eq!(measured(&[start, &first, rest].concat()), None);
}

#[test]
fn a_jpeg_has_one_size() {
    let note = || segment(0xE1, &[&jpeg(&[jpeg_size(160, 120)])]);
    let photo = jpeg(&[note(), jpeg_size(300, 200)]);
    assert_eq!(measured(&photo), Some((300, 200, 1)), "not its preview's");
    let filled = [&[0xFF, 0xD8, 0xFF, 0xFF][..], &photo[2..]].concat();
    assert_eq!(measured(&filled), Some((300, 200, 1)));
    let two = jpeg(&[jpeg_size(300, 200), jpeg_size(9000, 9000)]);
    assert_eq!(measured(&two), None);
    assert_eq!(measured(&jpeg(&[note()])), None, "none");
    assert_eq!(measured(&jpeg(&[jpeg_size(300, 0)])), None, "no height yet");
}

#[test]
fn a_file_cut_off_before_its_pixels_isnt_measured() {
    for kind in samples::KINDS {
        let whole = plain(kind);
        for end in 0..30.min(whole.len()) {
            assert_eq!(measured(&whole[..end]), None, "{kind:?} at {end}");
        }
    }
    for kind in [Notes::Gif, Notes::WebP] {
        let whole = plain(kind);
        assert_eq!(measured(&whole[..whole.len() - 1]), None, "{kind:?}");
    }
    assert_eq!(measured(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
}

#[test]
fn a_picture_fits_by_its_sides_and_all_its_frames() {
    let of = |width, height, frames| Picture {
        kind: Kind::Gif,
        width,
        height,
        frames,
    };
    assert!(of(8000, 5000, 1).fits(MAX_PIXELS));
    assert!(!of(8000, 5001, 1).fits(MAX_PIXELS));
    assert!(of(8192, 1, 1).fits(MAX_PIXELS));
    assert!(!of(8193, 1, 1).fits(MAX_PIXELS));
    assert!(!of(1, 8193, 1).fits(MAX_PIXELS));
    assert!(of(500, 500, 160).fits(MAX_PIXELS));
    assert!(!of(500, 500, 161).fits(MAX_PIXELS));
    assert!(!of(8192, 8192, u64::MAX).fits(MAX_PIXELS));
    assert!(of(1, 1, MAX_FRAMES).fits(MAX_PIXELS));
    assert!(!of(1, 1, MAX_FRAMES + 1).fits(MAX_PIXELS));
}

#[test]
fn a_picture_that_isnt_shown_says_why() {
    let why = |bytes: &[u8], max| shown(Cursor::new(bytes), max).map(|p| p.frames);
    let good = plain(Notes::Gif);
    assert_eq!(why(good, MAX_PIXELS), Ok(2));
    assert_eq!(why(good, 6 * 4 * 2 - 1), Err(NotShown::TooLarge));
    for kind in [Notes::Gif, Notes::WebP] {
        let cut = samples::cut_off(kind);
        assert_eq!(why(&cut, MAX_PIXELS), Err(NotShown::Damaged), "{kind:?}");
    }
    assert_eq!(why(&good[..20], MAX_PIXELS), Err(NotShown::Damaged));
    let other = b"<svg xmlns='http://www.w3.org/2000/svg'/>";
    assert_eq!(why(other, MAX_PIXELS), Err(NotShown::OtherKind));
}

/// Reads `good` and then fails.
struct Failing<'a>(&'a [u8]);

impl Read for Failing<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self.0.read(into)? {
            0 => Err(io::ErrorKind::ConnectionReset.into()),
            n => Ok(n),
        }
    }
}

impl Seek for Failing<'_> {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::NotSeekable.into())
    }
}

#[test]
fn a_file_that_cant_be_read_isnt_called_damaged() {
    let unread = Err(NotShown::Unreadable(io::ErrorKind::ConnectionReset));
    for kind in samples::KINDS {
        for end in [0, 5, 30] {
            assert_eq!(measure(Failing(&plain(kind)[..end])), unread, "{kind:?}");
        }
    }
    let again = shown(Failing(plain(Notes::Gif)), MAX_PIXELS);
    let unread = NotShown::Unreadable(io::ErrorKind::NotSeekable);
    assert_eq!(again, Err(unread));
}

/// A photo with its depth has some megabytes before its pixels.
#[test]
fn much_before_the_pixels_is_measured_by_itself() {
    let photo = |segments: usize| {
        let more = segment(0xE1, &[&vec![0; 65_000]]).repeat(segments);
        jpeg(&[more, jpeg_size(300, 200)])
    };
    let size = |p: Picture| (p.width, p.height);
    for few in [0, 10] {
        let measured = measure_light(&photo(few)[..]).map(|p| p.map(size));
        assert_eq!(measured, Some(Ok((300, 200))));
    }
    assert_eq!(measure_light(&photo(100)[..]), None);
    assert_eq!(measure(&photo(100)[..]).map(size), Ok((300, 200)));
    assert_eq!(measure(&photo(300)[..]), Err(NotShown::TooLarge));
    // Any other kind keeps nothing.
    let note = png_chunk(b"tEXt", &vec![b'x'; 3_000_000]);
    let noted = png(&[note, png_chunk(b"IDAT", &[0; 8])]);
    assert!(measure_light(&noted[..]).is_some_and(|p| p.is_ok()));
}
