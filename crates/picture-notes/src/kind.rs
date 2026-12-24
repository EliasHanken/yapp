//! What a file is, from its first bytes: a name can say anything.

/// A kind of picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Gif,
    WebP,
    /// One that can carry notes and that we can't take apart: HEIC, AVIF, JPEG XL,
    /// JPEG 2000, TIFF, Photoshop's and cameras' raw files.
    Other,
}

/// How much of a file's beginning [`Kind::of`] looks at.
pub const LOOK_AT: usize = 256;

impl Kind {
    /// What the file beginning with `head` is; `None` if it's no picture we know can carry
    /// notes. [`LOOK_AT`] bytes are enough.
    pub fn of(head: &[u8]) -> Option<Kind> {
        let head = head.get(..LOOK_AT).unwrap_or(head);
        Some(match head {
            [0xFF, 0xD8, 0xFF, ..] => Kind::Jpeg,
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', ..] => Kind::Png,
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Kind::Gif,
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => Kind::WebP,
            _ if is_other(head) => Kind::Other,
            _ => return None,
        })
    }
}

fn is_other(head: &[u8]) -> bool {
    const BEGINNINGS: [&[u8]; 12] = [
        // TIFF and the raw files built on it, in either byte order, and its big variant.
        b"II*\0",
        b"MM\0*",
        b"II+\0",
        b"MM\0+",
        // Olympus's, Panasonic's and Fujifilm's raw files.
        b"IIRO",
        b"IIRS",
        b"IIU\0",
        b"FUJIFILMCCD-RAW",
        // Photoshop.
        b"8BPS\0",
        // JPEG XL, bare and boxed; JPEG 2000.
        b"\xFF\x0A",
        b"\0\0\0\x0CJXL \r\n\x87\n",
        b"\0\0\0\x0CjP  \r\n\x87\n",
    ];
    BEGINNINGS.iter().any(|b| head.starts_with(b)) || is_heif(head)
}

/// HEIC, AVIF and Canon's newer raw files share a container with MP4 video, which names
/// its brands first.
fn is_heif(head: &[u8]) -> bool {
    const BRANDS: [&[u8; 4]; 12] = [
        b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs", b"mif1", b"msf1",
        b"avif", b"avis",
    ];
    let Some((size, rest)) = head.split_first_chunk::<4>() else {
        return false;
    };
    let Some(brands) = rest.strip_prefix(b"ftyp") else {
        return false;
    };
    let size = usize::try_from(u32::from_be_bytes(*size)).unwrap_or(usize::MAX);
    let brands = brands.get(..size.saturating_sub(8)).unwrap_or(brands);
    let (brands, _) = brands.as_chunks::<4>();
    // The second is a version number.
    (brands.iter().enumerate())
        .any(|(i, brand)| i != 1 && (BRANDS.contains(&brand) || brand == b"crx "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_that_cannot_be_cleaned_are_told_from_files_that_are_no_pictures() {
        for other in [
            &b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"[..],
            b"\0\0\0\x1Cftypmif1\0\0\0\0mif1avif",
            b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom",
            b"II*\0\x08\0\0\0",
            b"MM\0*\0\0\0\x08",
            b"\xFF\x0A\0\0",
            b"\0\0\0\x0CJXL \r\n\x87\n\0\0",
            b"8BPS\0\x01",
        ] {
            assert_eq!(Kind::of(other), Some(Kind::Other), "{other:?}");
        }
        for none in [
            &b""[..],
            b"\0",
            b"hello",
            b"%PDF-1.7",
            b"BM a list of things",
            b"PK\x03\x04",
            b"RIFF\0\0\0\0WAVEfmt ",
            // MP4 video, and a box that ends before the brand after it.
            b"\0\0\0\x18ftypisom\0\0\0\0isommp42",
            b"\0\0\0\x10ftypisom\0\0\0\0heic",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        ] {
            assert_eq!(Kind::of(none), None, "{none:?}");
        }
    }
}
