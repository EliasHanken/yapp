//! How many frames an image holds, read from its container without decoding pixels.
//! Clients decode every frame of an animation into memory, so the attachment screen
//! limits frames × width × height, not just the file size: a few kilobytes of GIF can
//! describe gigabytes of frames.

use std::io::{self, Read};

/// Frames in a PNG (1, or an APNG's count), GIF or WebP whose canvas is `canvas`
/// (width, height); `None` if the container is malformed or truncated, or a frame
/// reaches outside the canvas (then it is not shown as an image, so the canvas size
/// bounds every frame's).
pub fn frame_count<R: Read>(content_type: &str, r: &mut R, canvas: (u64, u64)) -> Option<u64> {
    let canvas = Canvas {
        w: canvas.0,
        h: canvas.1,
    };
    match content_type {
        "image/gif" => gif_frames(r, canvas).ok().flatten(),
        "image/png" => png_frames(r, canvas).ok().flatten(),
        "image/webp" => webp_frames(r, canvas).ok().flatten(),
        "image/jpeg" => Some(1),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Canvas {
    w: u64,
    h: u64,
}

impl Canvas {
    fn holds(self, x: u64, y: u64, w: u64, h: u64) -> bool {
        x + w <= self.w && y + h <= self.h
    }
}

fn gif_frames(r: &mut impl Read, canvas: Canvas) -> io::Result<Option<u64>> {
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
                let field = |i: usize| u64::from(u16::from_le_bytes([desc[i], desc[i + 1]]));
                if !canvas.holds(field(0), field(2), field(4), field(6)) {
                    return Ok(None);
                }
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

/// An APNG declares its frame count in `acTL`, before the image data, and each
/// frame's place in an `fcTL`. Without `acTL` it is a still PNG.
fn png_frames(r: &mut impl Read, canvas: Canvas) -> io::Result<Option<u64>> {
    if &read_array::<8>(r)? != b"\x89PNG\r\n\x1a\n" {
        return Ok(None);
    }
    let be = |b: &[u8]| u64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let (mut declared, mut controls) = (None, 0u64);
    loop {
        let head: [u8; 8] = read_array(r)?;
        let len = be(&head);
        match &head[4..] {
            b"acTL" if len >= 8 => {
                let data: [u8; 8] = read_array(r)?;
                declared = Some(be(&data));
                skip(r, len - 8 + 4)?;
            }
            b"fcTL" if len >= 20 => {
                let d: [u8; 20] = read_array(r)?;
                if !canvas.holds(be(&d[12..]), be(&d[16..]), be(&d[4..]), be(&d[8..])) {
                    return Ok(None);
                }
                controls += 1;
                skip(r, len - 20 + 4)?;
            }
            b"acTL" | b"fcTL" => return Ok(None),
            b"IDAT" if declared.is_none() => return Ok(Some(1)),
            b"IEND" => {
                return Ok(match declared {
                    None => Some(1),
                    Some(0) => None,
                    Some(n) => Some(n.max(controls)),
                });
            }
            _ => skip(r, len + 4)?, // data and CRC
        }
    }
}

/// An animated WebP has one `ANMF` chunk per frame, starting with its place.
fn webp_frames(r: &mut impl Read, canvas: Canvas) -> io::Result<Option<u64>> {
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
        consumed += 8 + padded;
        if &chunk[..4] != b"ANMF" {
            skip(r, padded)?;
            continue;
        }
        if len < 12 {
            return Ok(None);
        }
        let d: [u8; 12] = read_array(r)?;
        let u24 = |i: usize| u64::from(u32::from_le_bytes([d[i], d[i + 1], d[i + 2], 0]));
        if !canvas.holds(2 * u24(0), 2 * u24(3), u24(6) + 1, u24(9) + 1) {
            return Ok(None);
        }
        skip(r, padded - 12)?;
        frames += 1;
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

    /// Every test image has a 2×2 canvas.
    fn count(content_type: &str, bytes: &[u8]) -> Option<u64> {
        frame_count(content_type, &mut Cursor::new(bytes), (2, 2))
    }

    fn gif(frames: usize) -> Vec<u8> {
        gif_with_frame(frames, [0, 0, 2, 2])
    }

    /// `frames` frames at `[left, top, width, height]`.
    fn gif_with_frame(frames: usize, rect: [u16; 4]) -> Vec<u8> {
        let mut b = b"GIF89a".to_vec();
        b.extend([2, 0, 2, 0, 0x80, 0, 0]); // 2×2, 2-color global table follows
        b.extend([0, 0, 0, 255, 255, 255]);
        b.extend([0x21, 0xFF, 11]); // application extension (NETSCAPE loop)
        b.extend(b"NETSCAPE2.0");
        b.extend([3, 1, 0, 0, 0]);
        for _ in 0..frames {
            b.extend([0x21, 0xF9, 4, 0, 10, 0, 0, 0]); // graphic control
            b.push(0x2C); // image descriptor
            for v in rect {
                b.extend(v.to_le_bytes());
            }
            b.push(0);
            b.extend([2, 2, 0x4C, 0x01, 0]); // LZW data in one sub-block
        }
        b.push(0x3B);
        b
    }

    fn png(actl_frames: Option<u32>) -> Vec<u8> {
        png_with_frame(actl_frames, None)
    }

    /// An APNG whose second frame (after the image data) is `[width, height, x, y]`.
    fn png_with_frame(actl_frames: Option<u32>, late_frame: Option<[u32; 4]>) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            b.extend((data.len() as u32).to_be_bytes());
            b.extend(kind);
            b.extend(data);
            b.extend([0; 4]); // CRC (not checked)
        };
        chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0]);
        chunk(b"tEXt", &[b'x'; 300]);
        if let Some(n) = actl_frames {
            let mut d = n.to_be_bytes().to_vec();
            d.extend([0; 4]);
            chunk(b"acTL", &d);
        }
        chunk(b"IDAT", &[0; 8]);
        if let Some(rect) = late_frame {
            let mut d = 1u32.to_be_bytes().to_vec(); // sequence number
            for v in rect {
                d.extend(v.to_be_bytes());
            }
            d.extend([0; 6]); // delay and disposal
            chunk(b"fcTL", &d);
            chunk(b"fdAT", &[0; 8]);
        }
        chunk(b"IEND", &[]);
        b
    }

    fn webp(anmf: usize) -> Vec<u8> {
        webp_with_frame(anmf, [0, 0, 1, 1])
    }

    /// `anmf` frames at `[x, y, width, height]` (x and y even, as WebP requires).
    fn webp_with_frame(anmf: usize, rect: [u32; 4]) -> Vec<u8> {
        let u24 = |v: u32| v.to_le_bytes()[..3].to_vec();
        let mut frame = [
            u24(rect[0] / 2),
            u24(rect[1] / 2),
            u24(rect[2] - 1),
            u24(rect[3] - 1),
        ]
        .concat();
        frame.extend([0; 5]); // duration and flags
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
                chunk(b"ANMF", &frame);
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
    fn frames_reaching_outside_the_canvas_are_refused() {
        assert_eq!(
            count("image/gif", &gif_with_frame(1, [0, 0, 60_000, 60_000])),
            None
        );
        assert_eq!(
            count("image/gif", &gif_with_frame(1, [1, 0, 2, 2])),
            None,
            "offset"
        );
        assert_eq!(
            count("image/gif", &gif_with_frame(2, [1, 1, 1, 1])),
            Some(2),
            "inside"
        );
        assert_eq!(count("image/webp", &webp_with_frame(2, [0, 0, 3, 1])), None);
        assert_eq!(
            count("image/webp", &webp_with_frame(2, [2, 0, 1, 1])),
            None,
            "offset"
        );
        assert_eq!(
            count(
                "image/png",
                &png_with_frame(Some(2), Some([9000, 9000, 0, 0]))
            ),
            None
        );
        assert_eq!(
            count("image/png", &png_with_frame(Some(2), Some([1, 1, 1, 1]))),
            Some(2)
        );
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
