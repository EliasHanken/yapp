//! PNG: chunks, each a length, a name, what it holds and a checksum. Notes are in text
//! chunks, a time, an EXIF chunk and whatever programs add of their own.

use crate::Error;
use crate::orientation::Orientation;
use crate::reader::Reader;

/// The chunks that draw it: its size, pixels, colours, density and frames.
const DRAWS: [&[u8; 4]; 19] = [
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"cHRM", b"gAMA", b"iCCP", b"sBIT", b"sRGB",
    b"cICP", b"mDCV", b"cLLI", b"bKGD", b"pHYs", b"acTL", b"fcTL", b"fdAT", b"hIST",
];

pub(crate) fn clean(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut reader = Reader::new(bytes);
    let mut out = Vec::with_capacity(bytes.len());
    out.extend(reader.take(8)?);
    let (mut first, mut turned, mut drawn) = (true, false, false);
    loop {
        let whole = reader.rest();
        let length = u32::from_be_bytes(reader.array()?);
        let name: [u8; 4] = reader.array()?;
        let inside = reader.take(usize::try_from(length).map_err(|_| Error::Damaged)?)?;
        reader.take(4)?;
        let whole = &whole[..inside.len() + 12];
        // It says how large the picture is, so readers look for it here.
        if (&name == b"IHDR") != first {
            return Err(Error::Damaged);
        }
        first = false;
        if DRAWS.contains(&&name) {
            out.extend(whole);
            drawn |= &name == b"IDAT";
            if &name == b"IEND" {
                // Anything after it is none of the picture.
                return drawn.then_some(out).ok_or(Error::Damaged);
            }
        } else if &name == b"eXIf" {
            if let Some(turn) = Orientation::read(inside).filter(|_| !turned) {
                write(&mut out, b"eXIf", &turn.as_exif());
                turned = true;
            }
        } else if !name.iter().all(u8::is_ascii_alphabetic) || name[0].is_ascii_uppercase() {
            // A capital first says it can't be shown without this one, and we don't know it.
            return Err(Error::Damaged);
        }
    }
}

fn write(out: &mut Vec<u8>, name: &[u8; 4], inside: &[u8; 26]) {
    out.extend(26u32.to_be_bytes());
    let from = out.len();
    out.extend(name);
    out.extend(inside);
    let checksum = crc32(&out[from..]);
    out.extend(checksum.to_be_bytes());
}

/// PNG's checksum, for the few bytes we write ourselves.
pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_pngs() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }
}
