//! AVFoundation's own decoding, of two tiny made-up videos: red, then blue at half a
//! second, with a tone from there on (tests/fixtures/README.md).
#![allow(unsafe_code)] // Reading the pixels of a picture; see the block.

use std::path::PathBuf;
use std::time::Duration;

use super::*;
use crate::pixel_buffer;

const HALF: Duration = Duration::from_millis(500);
const RATE: u32 = 44_100;

fn prepared(name: &str) -> Prepared {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/videos");
    Prepared::new(&fixtures.join(name)).expect("prepared")
}

/// Its light, and its colour's blue and red, this far across and down.
fn pixel(frame: &Frame, across: f64, down: f64) -> [u8; 3] {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    let buffer = pixel_buffer(&frame.picture).expect("the system's own buffer");
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    // Colours are kept for two by two.
    let place = |side: u32, part: f64| (f64::from(side / 2) * part) as usize;
    let row = place(frame.picture.height, down);
    let column = place(frame.picture.width, across) * 2;
    // SAFETY: locked for reading while three bytes inside its planes are copied.
    unsafe {
        assert_eq!(CVPixelBufferLockBaseAddress(&buffer, read_only), 0);
        let at = |plane, row, column| {
            let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, plane).cast::<u8>();
            *base.add(CVPixelBufferGetBytesPerRowOfPlane(&buffer, plane) * row + column)
        };
        let all = [
            at(0, row * 2, column),
            at(1, row, column),
            at(1, row, column + 1),
        ];
        CVPixelBufferUnlockBaseAddress(&buffer, read_only);
        all
    }
}

fn colour(frame: &Frame, across: f64, down: f64) -> (u8, u8) {
    let [_, blue, red] = pixel(frame, across, down);
    (blue, red)
}

/// Whether its middle is red; it's blue otherwise.
fn is_red(frame: &Frame) -> bool {
    let (cb, cr) = colour(frame, 0.5, 0.5);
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

/// 60 pictures a second, and the first 1.25 s cut off without encoding it again: 75 of its 180
/// pictures are only there for the others.
#[test]
fn a_trimmed_video_begins_where_it_was_cut() {
    let video = prepared("trimmed.mp4");
    let about = video.about();
    assert_eq!((about.pictures, about.left_over), (180, 75));
    assert_eq!(about.length, Duration::from_millis(1_750));
    let mut decoder = video.open(Duration::ZERO, None).expect("open");
    let frames = frames(&mut *decoder);
    assert_eq!((frames.len(), frames[0].at), (105, Duration::ZERO));
    for frame in &frames {
        assert_eq!(
            is_red(frame),
            frame.at < Duration::from_millis(249),
            "{:?}",
            frame.at
        );
    }
}

/// Apple's encoder puts 48 ms of silence before the sound, and the file says so: twice what
/// others do.
#[test]
fn an_encoders_lead_in_isnt_heard() {
    let video = prepared("lead-in.mov");
    for from in [Duration::ZERO, Duration::from_millis(300)] {
        let mut decoder = video.open(from, Some(RATE)).expect("open");
        let tone = tone_at(sound(&mut *decoder));
        assert!((tone - 0.5).abs() < 0.02, "the tone begins at {tone}");
    }
}

/// Where a file says what's to be left out, the system does that itself on a Mac. What we do for
/// Windows (`apart/cutting.rs`) has to come to the same.
#[test]
fn what_is_cut_by_us_is_as_the_system_cuts_it() {
    // At which sample the tone begins in all of the sound, as Windows decoded it. Not as a Mac
    // does: that leaves out 2,112 samples of its own accord where a file says nothing.
    let files = [
        ("halves.mp4", Some(23_519)),
        ("lead-in.mov", Some(24_163)),
        ("turned.mov", None),
        ("corners.mov", None),
        ("trimmed.mp4", None),
    ];
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/videos");
    for (name, tone) in files {
        let good = std::fs::read(folder.join(name)).expect("read");
        // As it is; beginning 0x0F00 further in, which is 0.25 s for pictures and less for
        // sound; and ending after half its length then.
        let (mut later, mut less) = (good.clone(), good.clone());
        for at in 0..good.len() - 20 {
            if &good[at..at + 4] == b"elst" {
                later[at + 18] += 0x0F;
                less[at + 18] += 0x0F;
                let plays = &mut less[at + 12..at + 16];
                let length = u32::from_be_bytes(plays.try_into().expect("four bytes"));
                plays.copy_from_slice(&(length / 2).to_be_bytes());
            }
        }
        for (what, bytes) in [("", &good), (", cut", &later), (", less", &less)] {
            let file = tempfile::NamedTempFile::new().expect("a file");
            std::fs::write(file.path(), bytes).expect("written");
            for from in [Duration::ZERO, Duration::from_millis(210)] {
                let case = format!("{name}{what}, from {from:?}");
                let rate = tone.map(|_| RATE);
                let theirs = Prepared::new(file.path()).expect("prepared");
                let mut theirs = theirs.open(from, rate).expect("open");
                let (mut ours, cuts, _file) = apart::tests::cut_here(file.path(), from, None);
                let due = |decoder: &mut dyn Decoder| -> Vec<Duration> {
                    frames(decoder).iter().map(|frame| frame.at).collect()
                };
                let (these, those) = (due(&mut *ours), due(&mut *theirs));
                assert_eq!(these.len(), those.len(), "{case}: {these:?}, {those:?}");
                for (this, that) in these.iter().zip(&those) {
                    let off = this.abs_diff(*that);
                    assert!(off < Duration::from_millis(2), "{case}: {this:?}, {that:?}");
                }
                if let Some(tone) = tone {
                    let ours = f64::from(tone) / f64::from(RATE) - cuts.sound.begins.as_secs_f64();
                    let theirs = tone_at(sound(&mut *theirs));
                    assert!((ours - theirs).abs() < 0.001, "{case}: {ours}, {theirs}");
                }
            }
        }
    }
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

/// The right way up, and not as in a mirror, whichever way the camera was held.
#[test]
fn every_corner_is_where_it_belongs() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let file = std::fs::read(file.join("tests/fixtures/videos/corners.mov")).expect("read");
    let matrix = file.windows(4).position(|w| w == b"tkhd").expect("tkhd") + 44;
    let [one, minus, none] = [1_i32 << 16, -1 << 16, 0];
    // As it was encoded, the topmost row first.
    let (red, green, blue, white) = ('r', 'g', 'b', 'w');
    let encoded = [green, white, red, blue];
    let shown = [
        ([one, none, none, one], encoded),
        // By 90, 180 and 270 degrees to the right.
        ([none, one, minus, none], [red, green, blue, white]),
        ([minus, none, none, minus], [blue, red, white, green]),
        ([none, minus, one, none], [white, blue, green, red]),
        // As from a camera that shows people themselves.
        ([minus, none, none, one], [white, green, blue, red]),
    ];
    for ([a, b, c, d], corners) in shown {
        let mut turned = file.clone();
        for (n, value) in [(0, a), (1, b), (3, c), (4, d)] {
            turned[matrix + 4 * n..][..4].copy_from_slice(&value.to_be_bytes());
        }
        let mut copy = tempfile::NamedTempFile::new().expect("a file");
        std::io::Write::write_all(&mut copy, &turned).expect("written");
        let video = Prepared::new(copy.path()).expect("prepared");
        let mut decoder = video.open(Duration::ZERO, None).expect("open");
        let frame = decoder.frame().expect("a picture").expect("one");
        let (width, height) = (frame.picture.width, frame.picture.height);
        assert_eq!((width, height), (video.about().width, video.about().height));
        assert_eq!(width < height, a == 0);
        let places = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
        let seen = places.map(|(x, y)| match colour(&frame, x, y) {
            (cb, 200..) if cb < 128 => red,
            (200.., cr) if cr < 128 => blue,
            (..100, ..100) => green,
            (120..136, 120..136) => white,
            other => panic!("no such colour: {other:?}"),
        });
        assert_eq!(seen, corners, "{a} {b} {c} {d}");
    }
}

/// Also from a place after it.
#[test]
fn a_turned_video_with_a_damaged_picture_comes_to_an_end() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut file = std::fs::read(file.join("tests/fixtures/videos/turned.mov")).expect("read");
    // Of the fifth of its pictures there's a byte left.
    let sizes = file.windows(4).position(|w| w == b"stsz").expect("stsz") + 16;
    file[sizes + 4 * 4..][..4].copy_from_slice(&1_u32.to_be_bytes());
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut copy = tempfile::NamedTempFile::new().expect("a file");
        std::io::Write::write_all(&mut copy, &file).expect("written");
        let video = Prepared::new(copy.path()).expect("prepared");
        let opened = video.open(Duration::from_millis(300), None);
        if let Ok(mut decoder) = opened {
            while let Ok(Some(_)) = decoder.frame() {}
        }
        done.send(()).expect("still waited for");
    });
    let patience = Duration::from_secs(20);
    assert_eq!(ended.recv_timeout(patience), Ok(()), "it's never done");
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

/// HDR's light and colours are brought to what a window shows: a grey of 71 % and a red.
#[test]
fn hdr_comes_out_as_a_window_shows_it() {
    let video = prepared("hdr.mov");
    let mut decoder = video.open(Duration::ZERO, None).expect("open");
    let frame = decoder.frame().expect("a picture").expect("one");
    // Taken as they are they'd be 182, 128, 128 and 182, 100, 155.
    for (across, expected) in [(0.25, [144, 128, 128]), (0.75, [145, 87, 201])] {
        let seen = pixel(&frame, across, 0.5);
        let near = |(a, b): (u8, u8)| a.abs_diff(b) <= 6;
        assert!(
            seen.into_iter().zip(expected).all(near),
            "{seen:?} rather than {expected:?}"
        );
    }
}
