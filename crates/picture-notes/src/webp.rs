//! WebP: chunks, each a name and a length, padded to an even one. An animation's frames are
//! chunks with chunks in them. Notes are in an EXIF and an XMP chunk and in unknown ones.

use crate::Error;
use crate::orientation::Orientation;
use crate::reader::Reader;

/// The bits in `VP8X` that say there's an EXIF and an XMP chunk.
const HAS_EXIF: u8 = 0x08;
const HAS_XMP: u8 = 0x04;
/// How long a frame's own fields are, before its chunks.
const FRAME_HEAD: usize = 16;

pub(crate) fn clean(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut reader = Reader::new(bytes);
    let head: [u8; 12] = reader.array()?;
    let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    let length = usize::try_from(length).map_err(|_| Error::Damaged)?;
    // Anything after what it says it holds is none of the picture.
    let mut reader = Reader::new(reader.take(length.checked_sub(4).ok_or(Error::Damaged)?)?);
    let mut out = Vec::with_capacity(bytes.len());
    out.extend(head);
    // Where the bits are, once there.
    let mut flags = None;
    let (mut turned, mut drawn) = (false, false);
    while let Some((name, inside)) = chunk(&mut reader)? {
        match &name {
            b"VP8X" if flags.is_none() => {
                let fields = inside.get(..10).ok_or(Error::Damaged)?;
                let at = out.len() + 8;
                write(&mut out, &name, fields);
                out[at] &= !(HAS_EXIF | HAS_XMP);
                flags = Some(at);
            }
            b"VP8 " | b"VP8L" => {
                write(&mut out, &name, inside);
                drawn = true;
            }
            b"ALPH" | b"ANIM" | b"ICCP" => write(&mut out, &name, inside),
            b"ANMF" => {
                write(&mut out, &name, &frame(inside)?);
                drawn = true;
            }
            b"EXIF" => {
                let tiff = inside.strip_prefix(b"Exif\0\0").unwrap_or(inside);
                if let (Some(turn), Some(at), false) = (Orientation::read(tiff), flags, turned) {
                    write(&mut out, &name, &turn.as_exif());
                    out[at] |= HAS_EXIF;
                    turned = true;
                }
            }
            _ => {}
        }
    }
    let length = u32::try_from(out.len() - 8).map_err(|_| Error::Damaged)?;
    out[4..8].copy_from_slice(&length.to_le_bytes());
    drawn.then_some(out).ok_or(Error::Damaged)
}

/// A frame of an animation with only the chunks that draw it.
fn frame(inside: &[u8]) -> Result<Vec<u8>, Error> {
    let mut reader = Reader::new(inside);
    let mut out = Vec::with_capacity(inside.len());
    out.extend(reader.take(FRAME_HEAD)?);
    while let Some((name, inside)) = chunk(&mut reader)? {
        if matches!(&name, b"ALPH" | b"VP8 " | b"VP8L") {
            write(&mut out, &name, inside);
        }
    }
    Ok(out)
}

/// A chunk's name and what it holds.
type Chunk<'a> = ([u8; 4], &'a [u8]);

/// The next chunk; `None` at the end.
fn chunk<'a>(reader: &mut Reader<'a>) -> Result<Option<Chunk<'a>>, Error> {
    if reader.rest().is_empty() {
        return Ok(None);
    }
    let name = reader.array()?;
    let length = u32::from_le_bytes(reader.array()?);
    let inside = reader.take(usize::try_from(length).map_err(|_| Error::Damaged)?)?;
    if length % 2 == 1 {
        // Some leave out the last one's padding.
        reader.next();
    }
    Ok(Some((name, inside)))
}

fn write(out: &mut Vec<u8>, name: &[u8; 4], inside: &[u8]) {
    // At most as long as a chunk that was read.
    let length = u32::try_from(inside.len()).unwrap_or(u32::MAX);
    out.extend(name);
    out.extend(length.to_le_bytes());
    out.extend(inside);
    if length % 2 == 1 {
        out.push(0);
    }
}
