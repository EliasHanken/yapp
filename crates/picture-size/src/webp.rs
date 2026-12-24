//! A WebP is its pixels alone, or has chunks beside them. Then it says its size first
//! (`VP8X`), and each frame says its own (`ANMF`).

use std::io::{self, Read};

use crate::read::{read_array, skip};
use crate::{Canvas, Measured, NotShown};

pub(crate) fn measure(file: &mut impl Read) -> Measured {
    let head: [u8; 12] = read_array(file)?;
    let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    let mut left = u64::from(length).saturating_sub(4);
    let (mut whole, mut pixels, mut frames) = (None, false, 0);
    while left > 0 {
        let Some(chunk) = Chunk::next(file, &mut left)? else {
            return Err(NotShown::Damaged);
        };
        let mut inside = file.take(chunk.length);
        match &chunk.name {
            b"VP8X" if whole.is_none() => {
                let [_, _, _, _, size @ ..]: [u8; 10] = read_array(&mut inside)?;
                whole = Some(size_less_one(size));
            }
            b"ANMF" => {
                if !frame_agrees(&mut inside, whole)? {
                    return Err(NotShown::Damaged);
                }
                frames += 1;
            }
            b"VP8 " | b"VP8L" => {
                let size = size_of_pixels(&chunk.name, &mut inside)?;
                whole = whole.or(size);
                if size.is_none() || size != whole {
                    return Err(NotShown::Damaged);
                }
                pixels = true;
            }
            b"VP8X" => return Err(NotShown::Damaged),
            _ => {}
        }
        let rest = inside.limit() + chunk.padding();
        skip(file, rest)?;
    }
    match skip(file, CHUNK_HEAD) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
        Err(error) => return Err(error.into()),
        Ok(()) => return Err(NotShown::Damaged),
    }
    if frames == 0 && !pixels {
        return Err(NotShown::Damaged);
    }
    let canvas = whole.ok_or(NotShown::Damaged)?;
    Ok((canvas, frames.max(1)))
}

/// Whether the frame in `file` is whole and stays on the canvas.
fn frame_agrees(file: &mut io::Take<impl Read>, canvas: Option<Canvas>) -> io::Result<bool> {
    let [x1, x2, x3, y1, y2, y3, size @ .., _, _, _, _]: [u8; 16] = read_array(file)?;
    let frame = size_less_one(size);
    let (x, y) = (2 * u24([x1, x2, x3]), 2 * u24([y1, y2, y3]));
    if !canvas.is_some_and(|canvas| canvas.holds(x, y, frame)) {
        return Ok(false);
    }
    let mut left = file.limit();
    let (mut pixels, mut after_alpha) = (false, false);
    while left > 0 {
        let Some(chunk) = Chunk::next(file, &mut left)? else {
            return Ok(false);
        };
        let mut inside = file.take(chunk.length);
        match &chunk.name {
            b"VP8 " | b"VP8L" => {
                if size_of_pixels(&chunk.name, &mut inside)? != Some(frame) {
                    return Ok(false);
                }
                pixels = true;
            }
            _ if after_alpha => return Ok(false),
            _ => {}
        }
        after_alpha = &chunk.name == b"ALPH";
        let rest = inside.limit() + chunk.padding();
        skip(file, rest)?;
    }
    Ok(pixels)
}

const CHUNK_HEAD: u64 = 8;

/// A named part of the file.
struct Chunk {
    name: [u8; 4],
    length: u64,
}

impl Chunk {
    /// The next one of the `left` bytes, which it takes off them; `None` if it's longer.
    fn next(file: &mut impl Read, left: &mut u64) -> io::Result<Option<Chunk>> {
        let name = read_array(file)?;
        let length = u32::from_le_bytes(read_array(file)?).into();
        let chunk = Chunk { name, length };
        let after = left.checked_sub(CHUNK_HEAD + length + chunk.padding());
        Ok(after.map(|after| {
            *left = after;
            chunk
        }))
    }

    /// Its length is made even.
    fn padding(&self) -> u64 {
        self.length % 2
    }
}

/// How large the pixels say they are, in either way of coding them.
fn size_of_pixels(name: &[u8; 4], file: &mut impl Read) -> io::Result<Option<Canvas>> {
    if name == b"VP8L" {
        let [mark, size @ ..]: [u8; 5] = read_array(file)?;
        let size = u32::from_le_bytes(size);
        return Ok((mark == 0x2F).then_some(Canvas {
            width: (size & 0x3FFF) + 1,
            height: ((size >> 14) & 0x3FFF) + 1,
        }));
    }
    let [_, _, _, mark @ .., w1, w2, h1, h2]: [u8; 10] = read_array(file)?;
    // The two highest bits only say how to scale it.
    let side = |low, high| u32::from(u16::from_le_bytes([low, high]) & 0x3FFF);
    Ok((mark == [0x9D, 0x01, 0x2A]).then_some(Canvas {
        width: side(w1, w2),
        height: side(h1, h2),
    }))
}

fn size_less_one([w1, w2, w3, h1, h2, h3]: [u8; 6]) -> Canvas {
    Canvas {
        width: u24([w1, w2, w3]) + 1,
        height: u24([h1, h2, h3]) + 1,
    }
}

fn u24([low, middle, high]: [u8; 3]) -> u32 {
    u32::from_le_bytes([low, middle, high, 0])
}
