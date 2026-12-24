//! A JPEG says its size in the frame header, before the pixels.

use std::io::{self, Cursor, Read};

use image::ImageDecoder as _;
use image::codecs::jpeg::JpegDecoder;

use crate::read::{read_array, skip};
use crate::{Canvas, Measured, NotShown};

/// What comes before the pixels is kept while it's read, `at_most` so much.
pub(crate) fn measure(file: &mut impl Read, at_most: u64) -> Measured {
    let mut kept = Kept {
        file: file.take(at_most),
        bytes: Vec::new(),
    };
    let canvas = match before_pixels(&mut kept) {
        Err(NotShown::Damaged) if kept.file.limit() == 0 => return Err(NotShown::TooLarge),
        canvas => canvas?,
    };
    let decoder = JpegDecoder::new(Cursor::new(kept.bytes)).map_err(|_| NotShown::Damaged)?;
    match decoder.dimensions() == (canvas.width, canvas.height) {
        true => Ok((canvas, 1)),
        false => Err(NotShown::Damaged),
    }
}

/// Read up to the pixels, for the size given there.
fn before_pixels(file: &mut impl Read) -> Result<Canvas, NotShown> {
    skip(file, 2)?; // the start
    let mut canvas = None;
    loop {
        match marker(file)? {
            0xD9 => return Err(NotShown::Damaged),
            // These stand alone.
            0x01 | 0xD0..=0xD8 => {}
            name => {
                let length = u16::from_be_bytes(read_array(file)?);
                let Some(mut left) = length.checked_sub(2) else {
                    return Err(NotShown::Damaged);
                };
                if is_frame_header(name) {
                    if canvas.is_some() || left < 5 {
                        return Err(NotShown::Damaged);
                    }
                    let [_precision, h1, h2, w1, w2] = read_array(file)?;
                    canvas = Some(Canvas {
                        width: u16::from_be_bytes([w1, w2]).into(),
                        height: u16::from_be_bytes([h1, h2]).into(),
                    });
                    left -= 5;
                }
                skip(file, left.into())?;
                if name == PIXELS_FOLLOW {
                    return canvas.ok_or(NotShown::Damaged);
                }
            }
        }
    }
}

/// The last marker before the pixels.
const PIXELS_FOLLOW: u8 = 0xDA;

/// The next marker's name. Like decoders, it passes over filling, and over bytes that
/// belong to nothing.
fn marker(file: &mut impl Read) -> io::Result<u8> {
    while read_array(file)? != [0xFF] {}
    loop {
        match read_array(file)? {
            [0xFF | 0] => {}
            [name] => return Ok(name),
        }
    }
}

/// Every way of coding has a frame header of its own. The three left out are tables.
fn is_frame_header(name: u8) -> bool {
    matches!(name, 0xC0..=0xCF) && !matches!(name, 0xC4 | 0xC8 | 0xCC)
}

/// A file, and all that was read of it.
struct Kept<R> {
    file: R,
    bytes: Vec<u8>,
}

impl<R: Read> Read for Kept<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(into)?;
        self.bytes.extend_from_slice(&into[..n]);
        Ok(n)
    }
}
