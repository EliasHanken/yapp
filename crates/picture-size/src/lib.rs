//! How large a picture is, read from its container, and whether it can be shown.
//!
//! [`measure`] goes through the container, without decoding the pixels. A picture that's
//! damaged has no size.
//!
//! Clients decode every frame of an animation into memory: a few kilobytes of GIF can
//! describe gigabytes of frames. So it counts those too.
//!
//! [`shown`] says whether a picture can be shown: it's measured, it fits, and a GIF can be
//! read to its end. If not, [`NotShown`] says why.
//!
//! It reads files that strangers made, within limits, and keeps none of them.

mod gif;
mod jpeg;
mod png;
mod read;
mod webp;
mod whole;

use std::io::{self, Read, Seek};

use read::read_array;

/// The widest or tallest picture that's shown.
pub const MAX_SIDE: u32 = 8192;
/// The most pixels a picture that's shown has, all its frames together.
pub const MAX_PIXELS: u64 = 40_000_000;
/// The most frames a picture that's shown has. Each takes time, however small it is.
pub const MAX_FRAMES: u64 = 10_000;

/// The kinds of picture that are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Gif,
    WebP,
}

impl Kind {
    pub fn from_content_type(name: &str) -> Option<Kind> {
        [Kind::Jpeg, Kind::Png, Kind::Gif, Kind::WebP]
            .into_iter()
            .find(|kind| kind.content_type() == name)
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Kind::Jpeg => "image/jpeg",
            Kind::Png => "image/png",
            Kind::Gif => "image/gif",
            Kind::WebP => "image/webp",
        }
    }
}

/// Why a picture can't be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotShown {
    /// It's none of the kinds that are shown.
    OtherKind,
    /// It's damaged or cut off.
    Damaged,
    /// It would take too much to show ([`Picture::fits`]).
    TooLarge,
    /// Reading it took too long to tell, which says nothing of the picture.
    OutOfTime,
    /// The file couldn't be read, which says nothing of the picture either.
    Unreadable(io::ErrorKind),
}

impl From<io::Error> for NotShown {
    fn from(error: io::Error) -> NotShown {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => NotShown::Damaged,
            kind => NotShown::Unreadable(kind),
        }
    }
}

/// A picture as large as it says it is. No side is 0 and it has at least one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
}

impl Picture {
    /// Whether it takes no more than `max_pixels` to show, every frame at full size, no side
    /// is over [`MAX_SIDE`], and it has no more than [`MAX_FRAMES`].
    pub fn fits(&self, max_pixels: u64) -> bool {
        let canvas = u64::from(self.width) * u64::from(self.height);
        self.width <= MAX_SIDE
            && self.height <= MAX_SIDE
            && self.frames <= MAX_FRAMES
            && self.frames.saturating_mul(canvas) <= max_pixels
    }

    /// Whether `file`, which this was measured from, can be read to its end. Only a GIF is
    /// read for that ([`Kind::Gif`]), and it has to fit: a byte for each pixel is kept.
    pub fn read_whole(&self, mut file: impl Read + Seek) -> Result<(), NotShown> {
        if self.kind != Kind::Gif {
            return Ok(());
        }
        file.rewind()?;
        whole::read(file, self.frames)
    }
}

/// The picture in `file`, read from its start.
pub fn measure(file: impl Read) -> Result<Picture, NotShown> {
    measure_keeping(file, KEPT_AT_MOST)
}

/// [`measure`], where many are looked at at once: `None` if that takes more than a little
/// memory, as it does for a photo with depth or much else beside it.
pub fn measure_light(file: impl Read) -> Option<Result<Picture, NotShown>> {
    match measure_keeping(file, KEPT_LIGHTLY) {
        Err(NotShown::TooLarge) => None,
        measured => Some(measured),
    }
}

/// How much of a file is kept while it's measured: all that comes before a photo's pixels.
/// Few have more than 64 KB, and one with its depth has some megabytes.
const KEPT_AT_MOST: u64 = 16 * 1024 * 1024;
const KEPT_LIGHTLY: u64 = 1024 * 1024;

/// [`NotShown::TooLarge`] if more than `at_most` bytes would be kept.
fn measure_keeping(mut file: impl Read, at_most: u64) -> Result<Picture, NotShown> {
    let start: [u8; 12] = read_array(&mut file).map_err(|error| match error.into() {
        NotShown::Damaged => NotShown::OtherKind,
        why => why,
    })?;
    let kind = kind_of(&start).ok_or(NotShown::OtherKind)?;
    let mut whole = start.chain(file);
    let measured = match kind {
        Kind::Jpeg => jpeg::measure(&mut whole, at_most),
        Kind::Png => png::measure(&mut whole),
        Kind::Gif => gif::measure(&mut whole),
        Kind::WebP => webp::measure(&mut whole),
    };
    let (canvas, frames) = measured?;
    let (width, height) = (canvas.width, canvas.height);
    if width == 0 || height == 0 || frames == 0 {
        return Err(NotShown::Damaged);
    }
    Ok(Picture {
        kind,
        width,
        height,
        frames,
    })
}

/// The picture in `file`, if it can be shown and takes no more than `max_pixels` for that
/// ([`Picture::fits`]). This reads the whole file: not on a thread others wait for.
pub fn shown(mut file: impl Read + Seek, max_pixels: u64) -> Result<Picture, NotShown> {
    let picture = measure(&mut file)?;
    if !picture.fits(max_pixels) {
        return Err(NotShown::TooLarge);
    }
    picture.read_whole(file)?;
    Ok(picture)
}

fn kind_of(start: &[u8; 12]) -> Option<Kind> {
    match start {
        [0xFF, 0xD8, 0xFF, ..] => Some(Kind::Jpeg),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some(Kind::Gif),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => Some(Kind::WebP),
        _ if start.starts_with(png::SIGNATURE) => Some(Kind::Png),
        _ => None,
    }
}

/// What a picture is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Canvas {
    width: u32,
    height: u32,
}

impl Canvas {
    /// Whether a frame of this size at `x`, `y` stays on it.
    fn holds(self, x: u32, y: u32, frame: Canvas) -> bool {
        let within =
            |at: u32, size: u32, all: u32| at.checked_add(size).is_some_and(|end| end <= all);
        within(x, frame.width, self.width) && within(y, frame.height, self.height)
    }
}

/// A picture's canvas and how many frames it has.
type Measured = Result<(Canvas, u64), NotShown>;
