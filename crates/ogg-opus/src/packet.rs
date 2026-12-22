//! How long a packet plays, and whether its frames fit in it (RFC 6716, section 3): what a
//! decoder looks at before it decodes. What is inside a frame can't be wrong in that way:
//! any bytes decode to some sound.

use crate::{Error, MAX_PACKET_BYTES, MAX_PACKET_SAMPLES};

/// The largest frame.
const MAX_FRAME_BYTES: usize = 1275;

/// The samples `packet` plays, at most [`MAX_PACKET_SAMPLES`]. A packet that a decoder
/// would refuse is refused here.
pub(crate) fn samples(packet: &[u8]) -> Result<u64, Error> {
    if packet.len() > MAX_PACKET_BYTES {
        return Err(Error::Packet);
    }
    let (first, rest) = packet.split_first().ok_or(Error::Packet)?;
    let frames = frames(first & 0b11, rest).ok_or(Error::Packet)?;
    let samples = frames * frame_samples(first >> 3);
    match samples {
        1..=MAX_PACKET_SAMPLES => Ok(samples as u64),
        _ => Err(Error::Packet),
    }
}

/// How many frames `rest`, a packet after its first byte, holds in the way `code` says;
/// `None` if they don't fit.
fn frames(code: u8, mut rest: &[u8]) -> Option<usize> {
    let count = match code {
        0 => 1,
        1 if rest.len().is_multiple_of(2) => {
            rest = &rest[..rest.len() / 2];
            2
        }
        1 => return None,
        2 => {
            skip_sized_frames(&mut rest, 1)?;
            2
        }
        _ => many(&mut rest)?,
    };
    // One frame is left, or one of several alike.
    (rest.len() <= MAX_FRAME_BYTES).then_some(count)
}

/// Code 3: a byte with the number of frames and two flags, then the size of the padding at
/// the end, if there is any, and the sizes of all frames but the last, if they differ.
/// Leaves one frame in `rest`.
fn many(rest: &mut &[u8]) -> Option<usize> {
    let flags = next(rest)?;
    let count = usize::from(flags & 0b11_1111);
    if flags & 0x40 != 0 {
        let mut padding = 0;
        // 255 means 254 and another size after it.
        loop {
            let size = next(rest)?;
            padding += usize::from(size.min(254));
            if size < 255 {
                break;
            }
        }
        *rest = rest.get(..rest.len().checked_sub(padding)?)?;
    }
    if flags & 0x80 != 0 {
        skip_sized_frames(rest, count.checked_sub(1)?)?;
    } else {
        if count == 0 || !rest.len().is_multiple_of(count) {
            return None;
        }
        *rest = &rest[..rest.len() / count];
    }
    Some(count)
}

/// Goes past `count` sizes and then the frames of those sizes.
fn skip_sized_frames(rest: &mut &[u8], count: usize) -> Option<()> {
    let mut frames = 0;
    for _ in 0..count {
        let size = usize::from(next(rest)?);
        frames += match size {
            0..252 => size,
            // Too large for one byte: the next one counts in fours.
            _ => size + 4 * usize::from(next(rest)?),
        };
    }
    *rest = rest.get(frames..)?;
    Some(())
}

/// The next byte, taken off `rest`.
fn next(rest: &mut &[u8]) -> Option<u8> {
    let (byte, after) = rest.split_first()?;
    *rest = after;
    Some(*byte)
}

/// The samples of one frame, by the packet's configuration number (0 to 31).
fn frame_samples(config: u8) -> usize {
    const MS: usize = 48;
    let step = usize::from(config & 0b11);
    match config {
        // SILK
        0..12 => [10 * MS, 20 * MS, 40 * MS, 60 * MS][step],
        // Both
        12..16 => [10 * MS, 20 * MS][step & 1],
        // CELT
        _ => [120, 5 * MS, 10 * MS, 20 * MS][step],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packets_length_follows_its_mode_and_frame_count() {
        let len = |bytes: &[u8]| samples(bytes);
        assert_eq!(len(&[31 << 3]), Ok(960), "CELT, 20 ms");
        assert_eq!(len(&[16 << 3]), Ok(120), "CELT, 2.5 ms");
        assert_eq!(len(&[1 << 3 | 1]), Ok(1920), "SILK, two of 20 ms");
        assert_eq!(len(&[3 << 3 | 2, 0]), Ok(5760), "SILK, two of 60 ms");
        assert_eq!(len(&[15 << 3 | 3, 5]), Ok(4800), "hybrid, five of 20 ms");
        assert_eq!(len(&[16 << 3 | 3, 48]), Ok(5760), "48 of 2.5 ms");
    }

    #[test]
    fn a_packet_that_says_no_length_or_too_much_is_refused() {
        for bad in [
            &[][..],
            &[31 << 3 | 3],
            &[31 << 3 | 3, 0],
            &[31 << 3 | 3, 7],
            &[16 << 3 | 3, 49],
        ] {
            assert_eq!(samples(bad), Err(Error::Packet), "{bad:?}");
        }
        assert_eq!(samples(&vec![0; MAX_PACKET_BYTES + 1]), Err(Error::Packet));
    }

    /// CELT frames of 20 ms: one, two alike, two unlike, or as many as a byte says.
    const ONE: u8 = 31 << 3;
    const ALIKE: u8 = ONE | 1;
    const TWO: u8 = ONE | 2;
    const MANY: u8 = ONE | 3;
    /// In that byte: the frames have sizes of their own, and there is padding.
    const SIZES: u8 = 0x80;
    const PADDED: u8 = 0x40;

    /// `start`, then `rest` more bytes.
    fn with(start: &[u8], rest: usize) -> Vec<u8> {
        [start, &vec![7; rest]].concat()
    }

    #[test]
    fn frames_that_fit_their_packet_pass() {
        for (packet, frames, what) in [
            (with(&[ONE], 1275), 1, "the largest frame"),
            (with(&[ALIKE], 2 * 1275), 2, "two of them"),
            (with(&[TWO, 3], 3), 2, "the second is empty"),
            (
                with(&[TWO, 255, 255], 1275 + 1275),
                2,
                "a size of two bytes",
            ),
            (with(&[MANY, 3], 9), 3, "three alike"),
            (with(&[MANY, SIZES | 3, 0, 2], 7), 3, "three unlike"),
            (
                with(&[MANY, SIZES | 1], 4),
                1,
                "one, its size given by the packet's",
            ),
            (with(&[MANY, PADDED | 2, 5], 5 + 4), 2, "padding"),
            (
                with(&[MANY, PADDED | 2, 255, 0], 254 + 2),
                2,
                "padding of 254",
            ),
            (
                with(&[MANY, PADDED | SIZES | 2, 1, 4], 1 + 4 + 6),
                2,
                "both",
            ),
        ] {
            assert_eq!(samples(&packet), Ok(frames * 960), "{what}");
        }
    }

    #[test]
    fn frames_that_do_not_fit_their_packet_are_refused() {
        for (packet, what) in [
            (with(&[ONE], 1276), "a frame too large"),
            (with(&[ALIKE], 3), "no two alike in three bytes"),
            (with(&[ALIKE], 2 * 1276), "two too large"),
            (with(&[TWO], 0), "no size"),
            (with(&[TWO, 252], 0), "half a size"),
            (with(&[TWO, 4], 3), "a size past the end"),
            (with(&[TWO, 0], 1276), "the second too large"),
            (with(&[MANY, 3], 10), "no three alike in ten bytes"),
            (with(&[MANY, 1], 1276), "one too large"),
            (with(&[MANY, SIZES | 3, 1], 0), "a size missing"),
            (with(&[MANY, SIZES | 3, 5, 5], 9), "sizes past the end"),
            (with(&[MANY, SIZES | 2, 0], 1276), "the last too large"),
            (with(&[MANY, PADDED | 1], 0), "no padding size"),
            (
                with(&[MANY, PADDED | 1, 255], 0),
                "a padding size cut short",
            ),
            (with(&[MANY, PADDED | 1, 5], 4), "padding past the end"),
        ] {
            assert_eq!(samples(&packet), Err(Error::Packet), "{what}");
        }
    }
}
