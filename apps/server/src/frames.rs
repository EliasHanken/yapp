//! How many frames an image holds, read from its container without decoding pixels.
//! Clients decode every frame of an animation into memory, so the attachment screen
//! limits frames × width × height, not just the file size: a few kilobytes of GIF can
//! describe gigabytes of frames.

use std::io::{self, Read};

/// Frames in a PNG (1, or an APNG's declared count), GIF or WebP; `None` if the
/// container is malformed or truncated (then it is not shown as an image).
pub fn frame_count<R: Read>(content_type: &str, r: &mut R) -> Option<u64> {
    match content_type {
        "image/gif" => gif_frames(r).ok().flatten(),
        "image/png" => png_frames(r).ok().flatten(),
        "image/webp" => webp_frames(r).ok().flatten(),
        "image/jpeg" => Some(1),
        _ => None,
    }
}

fn gif_frames(r: &mut impl Read) -> io::Result<Option<u64>> {
    let head: [u8; 13] = read_array(r)?;
    if !matches!(&head[..6], b"GIF87a" | b"GIF89a") {
        return Ok(None);
    }
    skip_color_table(r, head[10])?;
    let mut frames = 0u64;
    loop {
        match read_array::<1>(r)?[0] {
            0x2C => {
                frames += 1;
                let desc: [u8; 9] = read_array(r)?;
                skip_color_table(r, desc[8])?;
                read_array::<1>(r)?; // LZW minimum code size
                skip_sub_blocks(r)?;
            }
            0x21 => {
                read_array::<1>(r)?; // extension label
                skip_sub_blocks(r)?;
            }
            0x3B => return Ok((frames > 0).then_some(frames)),
            _ => return Ok(None),
        }
    }
}

/// Skip the color table a GIF screen or image descriptor's `flags` announce, if any.
fn skip_color_table(r: &mut impl Read, flags: u8) -> io::Result<()> {
    if flags & 0x80 != 0 {
        skip(r, 3 << ((flags & 0x07) + 1))?;
    }
    Ok(())
}

fn skip_sub_blocks(r: &mut impl Read) -> io::Result<()> {
    loop {
        let len = read_array::<1>(r)?[0];
        if len == 0 {
            return Ok(());
        }
        skip(r, u64::from(len))?;
    }
}

/// An APNG declares its frames in `acTL`, which must come before the image data.
fn png_frames(r: &mut impl Read) -> io::Result<Option<u64>> {
    if &read_array::<8>(r)? != b"\x89PNG\r\n\x1a\n" {
        return Ok(None);
    }
    loop {
        let head: [u8; 8] = read_array(r)?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        match &head[4..] {
            b"acTL" => {
                let data: [u8; 8] = read_array(r)?;
                let n = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                return Ok((n > 0).then_some(u64::from(n)));
            }
            b"IDAT" | b"IEND" => return Ok(Some(1)),
            _ => skip(r, u64::from(len) + 4)?, // data and CRC
        }
    }
}

/// An animated WebP has one `ANMF` chunk per frame.
fn webp_frames(r: &mut impl Read) -> io::Result<Option<u64>> {
    let head: [u8; 12] = read_array(r)?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WEBP" {
        return Ok(None);
    }
    let riff_len = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
    let mut consumed = 4u64; // "WEBP"
    let mut frames = 0u64;
    while consumed < riff_len {
        let chunk: [u8; 8] = read_array(r)?;
        let len = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let padded = len + (len & 1);
        skip(r, padded)?;
        consumed += 8 + padded;
        if &chunk[..4] == b"ANMF" {
            frames += 1;
        }
    }
    Ok((consumed == riff_len).then_some(frames.max(1)))
}

fn read_array<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut buf = [0; N];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Read past `n` bytes; an early end is an error.
fn skip(r: &mut impl Read, n: u64) -> io::Result<()> {
    if io::copy(&mut r.take(n), &mut io::sink())? == n {
        Ok(())
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn count(content_type: &str, bytes: &[u8]) -> Option<u64> {
        frame_count(content_type, &mut Cursor::new(bytes))
    }

    fn gif(frames: usize) -> Vec<u8> {
        let mut b = b"GIF89a".to_vec();
        b.extend([2, 0, 2, 0, 0x80, 0, 0]); // 2×2, 2-color global table follows
        b.extend([0, 0, 0, 255, 255, 255]);
        b.extend([0x21, 0xFF, 11]); // application extension (NETSCAPE loop)
        b.extend(b"NETSCAPE2.0");
        b.extend([3, 1, 0, 0, 0]);
        for _ in 0..frames {
            b.extend([0x21, 0xF9, 4, 0, 10, 0, 0, 0]); // graphic control
            b.extend([0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0]); // image descriptor
            b.extend([2, 2, 0x4C, 0x01, 0]); // LZW data in one sub-block
        }
        b.push(0x3B);
        b
    }

    fn png(actl_frames: Option<u32>) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            b.extend((data.len() as u32).to_be_bytes());
            b.extend(kind);
            b.extend(data);
            b.extend([0; 4]); // CRC (not checked)
        };
        chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        chunk(b"tEXt", &[b'x'; 300]);
        if let Some(n) = actl_frames {
            let mut d = n.to_be_bytes().to_vec();
            d.extend([0; 4]);
            chunk(b"acTL", &d);
        }
        chunk(b"IDAT", &[0; 8]);
        chunk(b"IEND", &[]);
        b
    }

    fn webp(anmf: usize) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            body.extend(kind);
            body.extend((data.len() as u32).to_le_bytes());
            body.extend(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        };
        if anmf == 0 {
            chunk(b"VP8L", &[0; 5]);
        } else {
            chunk(b"VP8X", &[0x02, 0, 0, 0, 1, 0, 0, 1, 0, 0]);
            chunk(b"ANIM", &[0; 6]);
            for _ in 0..anmf {
                chunk(b"ANMF", &[0; 17]);
            }
        }
        let mut b = b"RIFF".to_vec();
        b.extend((body.len() as u32).to_le_bytes());
        b.extend(body);
        b
    }

    #[test]
    fn gif_frames_are_counted() {
        assert_eq!(count("image/gif", &gif(1)), Some(1));
        assert_eq!(count("image/gif", &gif(37)), Some(37));
    }

    #[test]
    fn apng_frames_are_counted_and_plain_png_is_one() {
        assert_eq!(count("image/png", &png(None)), Some(1));
        assert_eq!(count("image/png", &png(Some(500))), Some(500));
    }

    #[test]
    fn webp_frames_are_counted() {
        assert_eq!(count("image/webp", &webp(0)), Some(1));
        assert_eq!(count("image/webp", &webp(12)), Some(12));
    }

    #[test]
    fn jpeg_is_one_frame() {
        assert_eq!(count("image/jpeg", b"\xFF\xD8\xFF"), Some(1));
    }

    #[test]
    fn truncated_or_malformed_containers_count_as_unknown() {
        let g = gif(3);
        assert_eq!(count("image/gif", &g[..g.len() - 4]), None, "no trailer");
        assert_eq!(count("image/gif", b"GIF89a"), None);
        let p = png(Some(2));
        assert_eq!(count("image/png", &p[..40]), None, "cut before IDAT");
        let w = webp(3);
        assert_eq!(
            count("image/webp", &w[..w.len() - 5]),
            None,
            "chunk runs past end"
        );
        assert_eq!(count("image/webp", &webp(0)[..10]), None);
    }
}
