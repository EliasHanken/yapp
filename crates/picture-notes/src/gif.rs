//! GIF: blocks. Notes are in comments and in programs' own blocks (XMP is one).

use crate::Error;
use crate::reader::Reader;

/// The programs' blocks that say how it plays and its colours.
const KEPT: [&[u8; 11]; 3] = [b"NETSCAPE2.0", b"ANIMEXTS1.0", b"ICCRGBG1012"];

pub(crate) fn clean(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut reader = Reader::new(bytes);
    let mut out = Vec::with_capacity(bytes.len());
    let head: [u8; 13] = reader.array()?;
    out.extend(head);
    out.extend(colours(&mut reader, head[10])?);
    // How long the next frame shows: it goes with what it was written for.
    let mut timing: &[u8] = &[];
    let mut drawn = false;
    loop {
        match block(&mut reader) {
            Ok(Block::Frame(frame)) => {
                out.extend(timing);
                out.extend(frame);
                (timing, drawn) = (&[], true);
            }
            Ok(Block::Timing(block)) => timing = block,
            Ok(Block::Kept(block)) => out.extend(block),
            // Text drawn over it, which nothing shows any more.
            Ok(Block::Text) => timing = &[],
            Ok(Block::Note) => {}
            // Anything after its end is none of the picture; some leave the end out.
            Ok(Block::End) => break,
            // Cut off, or bytes that are no block: what was drawn so far is what's shown.
            Err(_) if drawn => break,
            Err(e) => return Err(e),
        }
    }
    out.push(0x3B);
    drawn.then_some(out).ok_or(Error::Damaged)
}

enum Block<'a> {
    Frame(&'a [u8]),
    Timing(&'a [u8]),
    Kept(&'a [u8]),
    Text,
    Note,
    End,
}

/// The next block, whole.
fn block<'a>(reader: &mut Reader<'a>) -> Result<Block<'a>, Error> {
    let whole = reader.rest();
    match reader.next() {
        Some(0x2C) => {
            let place: [u8; 9] = reader.array()?;
            colours(reader, place[8])?;
            reader.take(1)?;
            sub_blocks(reader)?;
            Ok(Block::Frame(read_of(whole, reader)))
        }
        Some(0x21) => {
            let [label] = reader.array()?;
            let inside = reader.rest();
            sub_blocks(reader)?;
            let block = read_of(whole, reader);
            let named =
                |name: &&[u8; 11]| inside.first() == Some(&11) && inside[1..].starts_with(*name);
            Ok(match label {
                0xF9 => Block::Timing(block),
                0xFF if KEPT.iter().any(named) => Block::Kept(block),
                0x01 => Block::Text,
                _ => Block::Note,
            })
        }
        Some(0x3B) | None => Ok(Block::End),
        Some(_) => Err(Error::Damaged),
    }
}

/// The table of colours that `flags` announce, if any.
fn colours<'a>(reader: &mut Reader<'a>, flags: u8) -> Result<&'a [u8], Error> {
    match flags & 0x80 {
        0 => Ok(&[]),
        _ => reader.take(3 << ((flags & 0x07) + 1)),
    }
}

/// Go past blocks that each begin with their length, up to and with the empty one.
fn sub_blocks(reader: &mut Reader) -> Result<(), Error> {
    loop {
        let [length] = reader.array()?;
        if length == 0 {
            return Ok(());
        }
        reader.take(usize::from(length))?;
    }
}

/// The part of `whole` that `reader`, which began there, has read.
fn read_of<'a>(whole: &'a [u8], reader: &Reader) -> &'a [u8] {
    &whole[..whole.len() - reader.rest().len()]
}
