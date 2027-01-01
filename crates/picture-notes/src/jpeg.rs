//! JPEG: segments, each a marker and a length, then the pixels, which end at the next
//! marker. Notes are in `APP` segments and comments, and anything can follow the end: a
//! second picture, a short video, a phone maker's own data.

use crate::Error;
use crate::orientation::Orientation;
use crate::reader::Reader;

const START: u8 = 0xD8;
const END: u8 = 0xD9;
const SCAN: u8 = 0xDA;
const APP0: u8 = 0xE0;
const APP1: u8 = 0xE1;
const APP2: u8 = 0xE2;
const APP14: u8 = 0xEE;

pub(crate) fn clean(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut reader = Reader::new(bytes);
    reader.take(2)?;
    let mut out = Vec::with_capacity(bytes.len());
    out.extend([0xFF, START]);
    let (mut turned, mut framed, mut drawn) = (false, false, false);
    // How much was written when another picture began before this one's end.
    let mut another = None;
    while let Some(marker) = next_marker(&mut reader) {
        match marker {
            END => {
                out.extend([0xFF, END]);
                break;
            }
            // Alone, without a length. Between segments they mean nothing.
            START if drawn => another = another.or(Some(out.len())),
            START | 0x01 | 0xD0..=0xD7 => {}
            SCAN => {
                write(&mut out, SCAN, segment(&mut reader)?);
                out.extend(pixels(&mut reader)?);
                (drawn, another) = (true, None);
            }
            // Its size, said once and before the pixels: whoever looks there believes it, and
            // another after them could claim any.
            _ if is_frame_header(marker) => {
                if !framed && !drawn {
                    write(&mut out, marker, segment(&mut reader)?);
                    framed = true;
                    continue;
                }
                // It's the size of the next picture, if this one only has no end.
                out.truncate(another.ok_or(Error::Damaged)?);
                break;
            }
            // Its tables and restart interval.
            0xC0..=0xCF | 0xDB..=0xDF => write(&mut out, marker, segment(&mut reader)?),
            APP0 => {
                // Its version and density, without the small preview that can follow.
                if let Some(head) = starting(segment(&mut reader)?, b"JFIF\0", 12) {
                    write(&mut out, APP0, &[head, &[0, 0]].concat());
                }
            }
            APP1 => {
                let exif = segment(&mut reader)?.strip_prefix(b"Exif\0\0");
                if let Some(turn) = exif.and_then(Orientation::read).filter(|_| !turned) {
                    write(
                        &mut out,
                        APP1,
                        &[&b"Exif\0\0"[..], &turn.as_exif()].concat(),
                    );
                    turned = true;
                }
            }
            APP2 => {
                let segment = segment(&mut reader)?;
                if segment.starts_with(b"ICC_PROFILE\0") {
                    write(&mut out, APP2, segment);
                }
            }
            // How its colours are stored: without it some come out wrong.
            APP14 => {
                if let Some(head) = starting(segment(&mut reader)?, b"Adobe", 12) {
                    write(&mut out, APP14, head);
                }
            }
            _ => drop(segment(&mut reader)?),
        }
    }
    // A picture cut off in its pixels still shows what came, so it's no error.
    drawn.then_some(out).ok_or(Error::Damaged)
}

/// The next marker, past filling and stray bytes before it; `None` at the end.
fn next_marker(reader: &mut Reader) -> Option<u8> {
    while reader.next()? != 0xFF {}
    loop {
        match reader.next()? {
            0xFF => {}
            0x00 => while reader.next()? != 0xFF {},
            marker => return Some(marker),
        }
    }
}

/// Whether `marker` begins what says a picture's size: one for every way of coding. The three
/// left out are tables.
fn is_frame_header(marker: u8) -> bool {
    matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC)
}

/// What the segment whose marker was just read holds.
fn segment<'a>(reader: &mut Reader<'a>) -> Result<&'a [u8], Error> {
    let length = u16::from_be_bytes(reader.array()?);
    let inside = length.checked_sub(2).ok_or(Error::Damaged)?;
    reader.take(usize::from(inside))
}

/// The first `length` bytes of `segment` if it starts with `name`.
fn starting<'a>(segment: &'a [u8], name: &[u8], length: usize) -> Option<&'a [u8]> {
    (segment.starts_with(name)).then(|| segment.get(..length))?
}

/// The compressed pixels, up to the next marker or the end.
fn pixels<'a>(reader: &mut Reader<'a>) -> Result<&'a [u8], Error> {
    let rest = reader.rest();
    let end = (rest.windows(2))
        // In pixels 0xFF is followed by 0, a restart number, or more filling.
        .position(|two| two[0] == 0xFF && !matches!(two[1], 0x00 | 0xD0..=0xD7 | 0xFF))
        .unwrap_or(rest.len());
    reader.take(end)
}

fn write(out: &mut Vec<u8>, marker: u8, inside: &[u8]) {
    // It was read from a segment, or is a few bytes: the length fits.
    let length = u16::try_from(inside.len() + 2).unwrap_or(u16::MAX);
    out.extend([0xFF, marker]);
    out.extend(length.to_be_bytes());
    out.extend(inside);
}
