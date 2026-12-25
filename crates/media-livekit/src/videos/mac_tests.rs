//! AVFoundation's own decoding, of two tiny made-up videos: red, then blue at half a
//! second, with a tone from there on (tests/fixtures/README.md).
#![allow(unsafe_code)] // Reading the pixels of a picture; see the block.

use std::path::PathBuf;
use std::time::Duration;

use objc2_core_media::{
    CMTime, kCMTimeIndefinite, kCMTimeInvalid, kCMTimeNegativeInfinity, kCMTimePositiveInfinity,
};

use super::*;
use crate::pixel_buffer;

const HALF: Duration = Duration::from_millis(500);
const RATE: u32 = 44_100;

fn prepared(name: &str) -> Prepared {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/videos");
    Prepared::new(&fixtures.join(name)).expect("prepared")
}

/// Whether its middle is red; it's blue otherwise.
fn is_red(frame: &Frame) -> bool {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    let buffer = pixel_buffer(&frame.picture).expect("the system's own buffer");
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    let row = frame.picture.height as usize / 4;
    let column = (frame.picture.width as usize / 2) & !1;
    // SAFETY: locked for reading while two bytes inside its second plane are copied.
    let (cb, cr) = unsafe {
        assert_eq!(CVPixelBufferLockBaseAddress(&buffer, read_only), 0);
        let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, 1).cast::<u8>();
        let at = base.add(CVPixelBufferGetBytesPerRowOfPlane(&buffer, 1) * row + column);
        let both = (*at, *at.add(1));
        CVPixelBufferUnlockBaseAddress(&buffer, read_only);
        both
    };
    assert!(cb.abs_diff(cr) > 40, "a clear colour: {cb} {cr}");
    cr > cb
}

fn frames(decoder: &mut dyn Decoder) -> Vec<Frame> {
    std::iter::from_fn(|| decoder.frame().expect("a picture")).collect()
}

/// Where each stretch of sound begins, and all of it on the left.
fn sound(decoder: &mut dyn Decoder) -> (Duration, Vec<f32>) {
    let all: Vec<Sound> = std::iter::from_fn(|| decoder.sound().expect("sound")).collect();
    let first = all.first().expect("some sound").at;
    let left = all.iter().flat_map(|s| s.samples.iter().step_by(2));
    (first, left.copied().collect())
}

/// When the tone begins, counted from the beginning of the video.
fn tone_at((from, left): (Duration, Vec<f32>)) -> f64 {
    let begins = left.iter().position(|s| s.abs() > 0.02).expect("a tone");
    from.as_secs_f64() + begins as f64 / f64::from(RATE)
}

#[test]
fn pictures_and_sound_come_out_in_step() {
    let video = prepared("halves.mp4");
    let about = video.about();
    assert_eq!((about.width, about.height, about.pictures), (192, 128, 30));
    let mut decoder = video.open(Duration::ZERO, Some(RATE)).expect("open");
    let frames = frames(&mut *decoder);
    assert_eq!(frames.len(), 30);
    for frame in &frames {
        assert_eq!((frame.picture.width, frame.picture.height), (192, 128));
        assert_eq!(is_red(frame), frame.at < HALF, "{:?}", frame.at);
    }
    let tone = tone_at(sound(&mut *decoder));
    assert!((tone - 0.5).abs() < 0.025, "the tone begins at {tone}");
}

/// From elsewhere in it, both are where they were.
#[test]
fn a_jump_lands_in_step() {
    let video = prepared("halves.mp4");
    let from = Duration::from_millis(300);
    let mut decoder = video.open(from, Some(RATE)).expect("open");
    let frames = frames(&mut *decoder);
    let first = frames.first().expect("a picture");
    assert!(
        first.at.abs_diff(from) <= Duration::from_millis(34),
        "{:?}",
        first.at
    );
    assert!(is_red(first));
    let blue = frames.iter().find(|f| !is_red(f)).expect("blue");
    assert!(blue.at.abs_diff(HALF) < Duration::from_millis(2));
    let tone = tone_at(sound(&mut *decoder));
    assert!((tone - 0.5).abs() < 0.025, "the tone begins at {tone}");
}

#[test]
fn a_turned_video_comes_out_upright() {
    let video = prepared("turned.mov");
    assert_eq!((video.about().width, video.about().height), (128, 192));
    let mut decoder = video.open(Duration::ZERO, None).expect("open");
    assert_eq!(decoder.sound(), Ok(None), "none was asked for");
    let frames = frames(&mut *decoder);
    assert!(frames.len() >= 30, "{}", frames.len());
    let first = &frames[0];
    assert_eq!((first.picture.width, first.picture.height), (128, 192));
    assert!(is_red(first));
}

/// Its pictures are damaged and its index isn't: it ends with an error or early, never
/// with a crash.
#[test]
fn damaged_pictures_are_an_error() {
    let video = prepared("halves.mp4");
    let mut bytes = std::fs::read(&video.file).expect("read");
    let data = bytes
        .windows(4)
        .position(|w| w == b"mdat")
        .expect("samples")
        + 4;
    bytes[data..].iter_mut().for_each(|b| *b ^= 0x5A);
    std::fs::write(&video.file, bytes).expect("written");
    let Ok(mut decoder) = video.open(Duration::ZERO, None) else {
        return;
    };
    let read = std::iter::from_fn(|| decoder.frame().transpose()).take(31);
    let whole = read.filter(|f| f.is_ok()).count();
    assert!(whole < 30, "{whole} pictures of nothing");
}

/// The fixture `name`, its pictures said to be shown `width` by `height`.
fn said_to_be(name: &str, width: u32, height: u32) -> Result<Prepared, Refused> {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/videos");
    let mut bytes = std::fs::read(fixtures.join(name)).expect("read");
    let tkhd = bytes.windows(4).position(|w| w == b"tkhd").expect("tkhd");
    let length = u32::from_be_bytes(bytes[tkhd - 4..tkhd].try_into().expect("four")) as usize;
    // The last two fields: 16 bits before the point and 16 after.
    let end = tkhd - 4 + length;
    bytes[end - 8..end - 4].copy_from_slice(&(width << 16).to_be_bytes());
    bytes[end - 4..end].copy_from_slice(&(height << 16).to_be_bytes());
    let mut file = tempfile::NamedTempFile::new().expect("a file");
    std::io::Write::write_all(&mut file, &bytes).expect("written");
    Prepared::new(file.path())
}

/// AVFoundation raises an exception for a picture of nothing, and that would end the app.
#[test]
fn a_size_that_isnt_said_is_no_reason_to_crash() {
    for (width, height) in [(0, 0), (0, 128), (192, 0)] {
        let video = said_to_be("turned.mov", width, height).expect("prepared");
        assert_eq!((video.about().width, video.about().height), (128, 192));
        let mut decoder = video.open(Duration::ZERO, None).expect("open");
        assert!(is_red(&decoder.frame().expect("a picture").expect("one")));
    }
}

/// The other value AVFoundation would raise an exception for.
#[test]
fn only_time_that_goes_on_is_drawn() {
    // SAFETY: makes plain values.
    let step = |value, timescale| unsafe { CMTime::new(value, timescale) };
    assert!(super::mac::goes_on(step(1, 30)));
    assert!(super::mac::goes_on(step(46_080_000, 90_000)));
    // SAFETY: constants of the framework.
    let others = unsafe {
        [
            kCMTimeInvalid,
            kCMTimeIndefinite,
            kCMTimePositiveInfinity,
            kCMTimeNegativeInfinity,
        ]
    };
    let none = [step(0, 30), step(-1, 30), step(1, 0), step(1, -30)];
    for step in none.into_iter().chain(others) {
        assert!(!super::mac::goes_on(step), "{step:?}");
    }
}

#[test]
fn only_a_size_that_is_one_is_drawn() {
    for (width, height) in [(1080.0, 1920.0), (1.0, 1.0), (4096.0, 2304.0)] {
        assert!(super::mac::can_be_drawn(width, height));
    }
    for (width, height) in [
        (0.0, 0.0),
        (0.0, 128.0),
        (128.0, -1.0),
        (0.5, 128.0),
        (f64::NAN, 128.0),
        (128.0, f64::NAN),
        (f64::INFINITY, 128.0),
        (4097.0, 128.0),
        (2305.0, 2305.0),
    ] {
        assert!(
            !super::mac::can_be_drawn(width, height),
            "{width} by {height}"
        );
    }
}
