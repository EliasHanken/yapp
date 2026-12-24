//! A GIF says its size at the start, and each frame says its own and where it goes.

use std::io::{self, Read};

use crate::read::{read_array, skip};
use crate::{Canvas, Measured, NotShown};

pub(crate) fn measure(file: &mut impl Read) -> Measured {
    let head: [u8; 13] = read_array(file)?;
    let side = |low: u8, high: u8| u32::from(u16::from_le_bytes([low, high]));
    let canvas = Canvas {
        width: side(head[6], head[7]),
        height: side(head[8], head[9]),
    };
    skip_colors(file, head[10])?;
    let mut frames = 0;
    loop {
        match read_array(file)? {
            [0x2C] => {
                frames += 1;
                let place: [u8; 9] = read_array(file)?;
                let [x, y, width, height] = [0, 2, 4, 6].map(|i| side(place[i], place[i + 1]));
                if !canvas.holds(x, y, Canvas { width, height }) {
                    return Err(NotShown::Damaged);
                }
                skip_colors(file, place[8])?;
                read_array::<1>(file)?; // LZW minimum code size
                skip_blocks(file)?;
            }
            [0x21] => {
                read_array::<1>(file)?; // the extension's name
                skip_blocks(file)?;
            }
            [0x3B] => return Ok((canvas, frames)),
            _ => return Err(NotShown::Damaged),
        }
    }
}

/// Skip the list of colours that a screen's or a frame's `flags` announce, if any.
fn skip_colors(file: &mut impl Read, flags: u8) -> io::Result<()> {
    match flags & 0x80 {
        0 => Ok(()),
        _ => skip(file, 3 << ((flags & 0x07) + 1)),
    }
}

fn skip_blocks(file: &mut impl Read) -> io::Result<()> {
    loop {
        match read_array(file)? {
            [0] => return Ok(()),
            [length] => skip(file, length.into())?,
        }
    }
}
