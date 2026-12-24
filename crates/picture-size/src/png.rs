//! A PNG says its size in its first chunk. One that moves declares its frames in `acTL`,
//! before the pixels, and each frame's size and place in an `fcTL`.

use std::io::Read;

use crate::read::{read_array, skip};
use crate::{Canvas, Measured, NotShown};

pub(crate) const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

const CHECKSUM: u64 = 4;

pub(crate) fn measure(file: &mut impl Read) -> Measured {
    skip(file, SIGNATURE.len() as u64)?;
    let (length, name) = chunk(file)?;
    if (length, &name) != (13, b"IHDR") {
        return Err(NotShown::Damaged);
    }
    let [width, height] = numbers(file)?;
    let canvas = Canvas { width, height };
    skip(file, 13 - 8 + CHECKSUM)?;

    let (mut declared, mut placed) = (None, 0);
    loop {
        let (length, name) = chunk(file)?;
        let read = match &name {
            b"IHDR" => return Err(NotShown::Damaged),
            b"acTL" if length >= 8 => {
                let [frames, _plays] = numbers(file)?;
                declared = Some(u64::from(frames));
                8
            }
            b"fcTL" if length >= 20 => {
                let [_order, width, height, x, y] = numbers(file)?;
                if !canvas.holds(x, y, Canvas { width, height }) {
                    return Err(NotShown::Damaged);
                }
                placed += 1;
                20
            }
            b"acTL" | b"fcTL" => return Err(NotShown::Damaged),
            b"IDAT" if declared.is_none() => return Ok((canvas, 1)),
            b"IEND" => {
                let frames = match declared {
                    None => 1,
                    Some(0) => 0,
                    Some(n) => n.max(placed),
                };
                return Ok((canvas, frames));
            }
            _ => 0,
        };
        skip(file, length - read + CHECKSUM)?;
    }
}

/// The next chunk's length and name.
fn chunk(file: &mut impl Read) -> std::io::Result<(u64, [u8; 4])> {
    let [length] = numbers(file)?;
    Ok((length.into(), read_array(file)?))
}

fn numbers<const N: usize>(file: &mut impl Read) -> std::io::Result<[u32; N]> {
    let mut numbers = [0; N];
    for number in &mut numbers {
        *number = u32::from_be_bytes(read_array(file)?);
    }
    Ok(numbers)
}
