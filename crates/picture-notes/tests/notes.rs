//! Notes go, and the picture stays as it was.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor;

use image::metadata::Orientation;
use image::{AnimationDecoder as _, DynamicImage, ImageDecoder as _, ImageReader};
use yapp_picture_notes::samples::{
    KINDS, PLACE, PROFILE, moving_webp_with_notes, plain, png_chunk, progressive, segment,
    two_sizes, webp, webp_chunk, with_notes,
};
use yapp_picture_notes::{Error, Kind, without_notes};

fn holds(bytes: &[u8], words: &[u8]) -> bool {
    bytes.windows(words.len()).any(|w| w == words)
}

fn cleaned(bytes: &[u8]) -> Vec<u8> {
    without_notes(bytes).unwrap().expect("it had notes")
}

/// Its pixels as they're stored, and how to turn them, by another reader.
fn shown(bytes: &[u8]) -> (DynamicImage, Orientation) {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format();
    let mut decoder = reader.unwrap().into_decoder().unwrap();
    let turned = decoder.orientation().unwrap();
    (DynamicImage::from_decoder(decoder).unwrap(), turned)
}

/// The samples and every note in them, one by one.
const NOTES: [&[u8]; 7] = [
    PLACE.as_bytes(),
    b"Made-up Cameras",
    b"SERIAL-12345",
    b"xmpmeta",
    b"Photoshop",
    b"tIME",
    b"MPF\0",
];

#[test]
fn every_note_goes() {
    for kind in KINDS {
        let photo = with_notes(kind);
        assert!(holds(&photo, PLACE.as_bytes()), "{kind:?} has it at first");
        let clean = cleaned(&photo);
        for note in NOTES {
            let note_text = String::from_utf8_lossy(note);
            assert!(!holds(&clean, note), "{kind:?} still has {note_text}");
        }
        // The place's numbers: 12, 34 and 56, each over 1.
        let latitude = [0, 0, 0, 12, 0, 0, 0, 1, 0, 0, 0, 34];
        assert!(!holds(&clean, &latitude), "{kind:?}");
    }
}

#[test]
fn it_looks_the_same_and_is_still_the_right_way_up() {
    for kind in KINDS {
        let photo = with_notes(kind);
        let clean = cleaned(&photo);
        assert_eq!(Kind::of(&clean), Some(kind));
        let (pixels, turned) = shown(&clean);
        assert_eq!(pixels, shown(plain(kind)).0, "{kind:?}");
        assert_eq!(turned, shown(&photo).1, "{kind:?}");
        let expected = match kind {
            Kind::Gif => Orientation::NoTransforms,
            _ => Orientation::Rotate90,
        };
        assert_eq!(turned, expected, "{kind:?}");
    }
}

/// Little is added for that: a plain picture is what's left but for the turning and the
/// colours.
#[test]
fn a_picture_without_notes_is_left_alone() {
    for kind in KINDS {
        assert_eq!(without_notes(plain(kind)), Ok(None), "{kind:?}");
        let clean = cleaned(&with_notes(kind));
        assert_eq!(without_notes(&clean), Ok(None), "{kind:?}, a second time");
        assert!(clean.len() < plain(kind).len() + 120, "{kind:?}");
    }
}

#[test]
fn the_colour_profile_stays() {
    for kind in [Kind::Jpeg, Kind::WebP] {
        assert!(holds(&cleaned(&with_notes(kind)), PROFILE), "{kind:?}");
    }
    let (head, rest) = plain(Kind::Png).split_at(33);
    let colours = [
        png_chunk(b"iCCP", b"made-up\0\0colours"),
        png_chunk(b"gAMA", &[0, 0, 1, 0]),
    ];
    let photo = [head, &colours.concat(), rest].concat();
    assert_eq!(without_notes(&photo), Ok(None));
    let adobe = segment(0xEE, &[b"Adobe\0\x64\0\0\0\0\x01"]);
    let (head, rest) = plain(Kind::Jpeg).split_at(20);
    let photo = [head, &adobe, rest].concat();
    assert_eq!(without_notes(&photo), Ok(None));
}

#[test]
fn the_small_preview_in_the_first_segment_goes() {
    let whole = plain(Kind::Jpeg);
    let preview = segment(
        0xE0,
        &[b"JFIF\0\x01\x02\0\0\x01\0\x01\x01\x01", b"\x09\x08\x07"],
    );
    let photo = [&whole[..2], &preview, &whole[20..]].concat();
    assert_eq!(cleaned(&photo), whole);
}

/// A second one after the pixels would be believed by some readers, and looked at by none that
/// asks how large the picture is.
#[test]
fn a_jpeg_says_its_size_once() {
    for jpeg in [plain(Kind::Jpeg), progressive()] {
        assert_eq!(without_notes(&two_sizes(jpeg)), Err(Error::Damaged));
        // Every way of coding has a header of its own.
        for marker in (0xC0..=0xCF).filter(|m| ![0xC4, 0xC8, 0xCC].contains(m)) {
            let (drawn, end) = jpeg.split_at(jpeg.len() - 2);
            let other = segment(marker, &[&[8, 0xFF, 0xFF, 0xFF, 0xFF, 1, 1, 0x11, 0]]);
            let photo = [drawn, &other, end].concat();
            assert_eq!(without_notes(&photo), Err(Error::Damaged), "{marker:X}");
        }
    }
}

/// What phones and cameras write has more than one header in it too, but one picture's only.
#[test]
fn a_jpeg_with_others_in_it_or_after_it_is_still_one() {
    let (small, large) = (plain(Kind::Jpeg), progressive());
    assert_eq!(without_notes(large), Ok(None), "its pixels come in parts");
    assert_eq!(shown(large).0.width(), 24);
    // Previews in the notes, one beside the density and one in an editor's segment.
    let preview = segment(0xE0, &[b"JFXX\0\x10", small]);
    let editors = segment(0xED, &[b"Photoshop 3.0\08BIM\x04\x0C", small]);
    let (head, rest) = large.split_at(20);
    let with_previews = [head, &preview, &editors, rest].concat();
    assert_eq!(cleaned(&with_previews), large);
    // Several pictures in one file, each whole: for depth, a second camera or a larger one.
    let list = segment(0xE2, &[b"MPF\0MM\0*\0\0\0\x08\0\0"]);
    let several = [head, &list, rest, small, large, b"a short film"].concat();
    assert_eq!(cleaned(&several), large);
    // The first without an end: what it drew is what shows.
    for (first, next) in [(large, small), (small, large)] {
        let drawn = &first[..first.len() - 2];
        assert_eq!(cleaned(&[drawn, next].concat()), drawn);
        assert_eq!(without_notes(drawn), Ok(None));
    }
}

#[test]
fn an_animation_still_moves() {
    let clean = without_notes(plain(Kind::Gif)).unwrap();
    assert_eq!(clean, None, "its timing and repeats are no notes");
    let frames = |bytes: &[u8]| {
        let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes.to_vec())).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        (frames.into_iter())
            .map(|f| (f.delay().numer_denom_ms(), f.into_buffer()))
            .collect::<Vec<_>>()
    };
    let clean = cleaned(&with_notes(Kind::Gif));
    assert_eq!(frames(&clean).len(), 2);
    assert_eq!(frames(&clean), frames(plain(Kind::Gif)));

    let clean = cleaned(&moving_webp_with_notes());
    assert!(!holds(&clean, PLACE.as_bytes()), "beside or in the frames");
    let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(clean)).unwrap();
    assert!(decoder.has_animation());
    assert_eq!(decoder.into_frames().collect_frames().unwrap().len(), 2);
}

/// Some programs leave bytes between the parts, the end out, or stop in the middle of a
/// frame: what was drawn so far still shows.
#[test]
fn a_gif_that_breaks_off_ends_after_what_it_drew() {
    let whole = plain(Kind::Gif);
    let (all, end) = whole.split_at(whole.len() - 1);
    assert_eq!(end, b";");
    let more = [all, b"\0\0", PLACE.as_bytes(), end].concat();
    for (gif, why) in [(all, "no end"), (&more[..], "bytes that are no part")] {
        assert_eq!(cleaned(gif), whole, "{why}");
    }
    let clean = cleaned(&whole[..whole.len() - 6]);
    let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(&clean)).unwrap();
    let frames = decoder.into_frames().collect_frames().unwrap();
    assert_eq!(frames.len(), 1, "cut off in the second");
    assert!(clean.ends_with(end));
    let head = &whole[..13 + 768 + 4];
    assert_eq!(without_notes(head), Err(Error::Damaged), "nothing drawn");
}

/// What a PNG says of its size comes first and once, where readers look for it.
#[test]
fn a_png_begins_with_its_size() {
    let whole = plain(Kind::Png);
    let (start, size, rest) = (&whole[..8], &whole[8..33], &whole[33..]);
    let note = png_chunk(b"teXt", b"0123456789");
    for (photo, why) in [
        ([start, &note, size, rest], "a note first"),
        (
            [start, &png_chunk(b"gAMA", &[0; 4]), size, rest],
            "colours first",
        ),
        ([start, size, size, rest], "twice"),
    ] {
        assert_eq!(without_notes(&photo.concat()), Err(Error::Damaged), "{why}");
    }
}

#[test]
fn a_file_that_is_no_picture_or_another_kind_says_so() {
    assert_eq!(without_notes(b"hello"), Err(Error::NotAPicture));
    assert_eq!(without_notes(b""), Err(Error::NotAPicture));
    assert_eq!(
        without_notes(&with_notes(Kind::Other)),
        Err(Error::OtherKind)
    );
}

/// Whatever is taken from a picture, the answer is a clean picture or that it's damaged.
fn check_answer(bytes: &[u8], what: &str) {
    if let Ok(Some(clean)) = without_notes(bytes) {
        assert_eq!(without_notes(&clean), Ok(None), "{what}: not done at once");
        // An EXIF of only the turning can be longer than a broken one.
        assert!(clean.len() <= bytes.len() + 64, "{what}: grew");
    }
}

#[test]
fn a_cut_off_picture_is_no_trouble() {
    let mut photos: Vec<_> = KINDS.iter().map(|k| (*k, with_notes(*k))).collect();
    photos.push((Kind::WebP, moving_webp_with_notes()));
    photos.push((Kind::Jpeg, progressive().to_vec()));
    for (kind, photo) in photos {
        for end in 0..photo.len() {
            let what = format!("{kind:?} cut at {end}");
            check_answer(&photo[..end], &what);
            if let Ok(clean) = without_notes(&photo[..end]) {
                let clean = clean.unwrap_or_else(|| photo[..end].to_vec());
                assert!(!holds(&clean, PLACE.as_bytes()), "{what}");
            }
        }
    }
}

#[test]
fn odd_files_are_no_trouble() {
    let mut random = fastrand::Rng::with_seed(20261223);
    let mut photos: Vec<_> = KINDS.iter().map(|k| with_notes(*k)).collect();
    photos.push(moving_webp_with_notes());
    photos.push(progressive().to_vec());
    photos.push(two_sizes(progressive()));
    for round in 0..40_000 {
        let mut photo = random.choice(&photos).unwrap().clone();
        for _ in 0..random.usize(1..6) {
            let at = random.usize(..photo.len());
            let any = random.u8(..);
            photo[at] = *random.choice(&[0, 1, 0x7F, 0xFF, any]).unwrap();
        }
        check_answer(&photo, &format!("round {round}"));
    }
}

/// Lengths that claim more than there is, or nothing at all.
#[test]
fn claimed_lengths_are_not_believed() {
    let damaged = Err(Error::Damaged);
    let (head, rest) = plain(Kind::Png).split_at(33);
    let huge = [head, &[0xFF, 0xFF, 0xFF, 0xFF], b"tEXt", rest].concat();
    assert_eq!(without_notes(&huge), damaged);
    assert_eq!(without_notes(b"\xFF\xD8\xFF\xE1\0\0"), damaged);
    assert_eq!(without_notes(b"RIFF\0\0\0\0WEBP"), damaged);
    assert_eq!(without_notes(b"RIFF\xFF\xFF\xFF\xFFWEBPVP8 "), damaged);
    let short = webp(&[webp_chunk(b"VP8X", &[0; 3])]);
    assert_eq!(without_notes(&short), damaged);
    let frame = webp(&[webp_chunk(b"ANMF", &[0; 3])]);
    assert_eq!(without_notes(&frame), damaged);
}

/// As long as an upload can be: pixels full of the byte that could begin a marker.
#[test]
fn a_large_one_takes_a_moment() {
    let whole = plain(Kind::Jpeg);
    let (body, end) = whole.split_at(whole.len() - 2);
    let photo = [body, &[0xFF; 40 << 20], end].concat();
    let started = std::time::Instant::now();
    assert_eq!(without_notes(&photo), Ok(None));
    assert!(started.elapsed().as_secs() < 20);
}
