//! How large a codec's own settings say its pictures are. A decoder goes by these, whatever
//! the file around them says. Read only as far as the size, and never decoded.

use crate::Error;

/// Width and height.
pub(crate) type Size = (u32, u32);

/// The size of the pictures an H.264 parameter set is for, before anything is cropped.
pub(crate) fn h264(set: &[u8]) -> Result<Size, Error> {
    let bytes = plain(set.get(1..).unwrap_or_default());
    let mut bits = Bits::new(&bytes);
    let profile = bits.take(8)?;
    // What else it's compatible with, and its level.
    bits.take(16)?;
    bits.number()?;
    if !matches!(profile, 66 | 77 | 88) {
        let colours = bits.number()?;
        if colours == 3 {
            bits.take(1)?;
        }
        bits.number()?;
        bits.number()?;
        bits.take(1)?;
        if bits.flag()? {
            for list in 0..if colours == 3 { 12 } else { 8 } {
                if bits.flag()? {
                    bits.pass_scaling(if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.number()?;
    match bits.number()? {
        0 => {
            bits.number()?;
        }
        1 => {
            bits.take(1)?;
            bits.number()?;
            bits.number()?;
            let count = bits.number()?;
            if count > 255 {
                return Err(Error::Damaged);
            }
            for _ in 0..count {
                bits.number()?;
            }
        }
        _ => {}
    }
    bits.number()?;
    bits.take(1)?;
    let (across, down) = (bits.number()?, bits.number()?);
    // Rows of blocks, or of pairs of them where lines are interlaced.
    let rows = if bits.flag()? { 1 } else { 2 };
    let side = |blocks: u32, each: u32| blocks.checked_add(1)?.checked_mul(16 * each);
    size(side(across, 1), side(down, rows))
}

/// As [`h264`], for HEVC.
pub(crate) fn hevc(set: &[u8]) -> Result<Size, Error> {
    let bytes = plain(set.get(2..).unwrap_or_default());
    let mut bits = Bits::new(&bytes);
    bits.take(4)?;
    let layers = bits.take(3)?;
    bits.take(1)?;
    bits.pass(88 + 8)?;
    // Which of the layers under the first say their own profile and level.
    let mut more = 0;
    for _ in 0..layers {
        more += if bits.flag()? { 88 } else { 0 };
        more += if bits.flag()? { 8 } else { 0 };
    }
    if layers > 0 {
        bits.pass(2 * (8 - layers))?;
    }
    bits.pass(more)?;
    bits.number()?;
    if bits.number()? == 3 {
        bits.take(1)?;
    }
    size(Some(bits.number()?), Some(bits.number()?))
}

/// As [`h264`], for the head of an AV1 sequence.
pub(crate) fn av1(head: &[u8]) -> Result<Size, Error> {
    let mut bits = Bits::new(head);
    bits.take(4)?;
    if bits.flag()? {
        // A single picture: only its level.
        bits.take(5)?;
    } else {
        let mut delays = None;
        if bits.flag()? {
            bits.pass(64)?;
            if bits.flag()? {
                bits.number()?;
            }
            if bits.flag()? {
                delays = Some(bits.take(5)? + 1);
                bits.pass(32 + 5 + 5)?;
            }
        }
        let shows_later = bits.flag()?;
        for _ in 0..=bits.take(5)? {
            bits.take(12)?;
            if bits.take(5)? > 7 {
                bits.take(1)?;
            }
            if let Some(long) = delays
                && bits.flag()?
            {
                bits.pass(2 * long + 1)?;
            }
            if shows_later && bits.flag()? {
                bits.take(4)?;
            }
        }
    }
    let (across, down) = (bits.take(4)? + 1, bits.take(4)? + 1);
    let (width, height) = (bits.take(across)?, bits.take(down)?);
    size(width.checked_add(1), height.checked_add(1))
}

fn size(width: Option<u32>, height: Option<u32>) -> Result<Size, Error> {
    match (width, height) {
        (Some(width @ 1..), Some(height @ 1..)) => Ok((width, height)),
        _ => Err(Error::Damaged),
    }
}

/// `set` without the threes that keep two zeros and a small number apart in a stream.
fn plain(set: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(set.len());
    let mut zeros = 0;
    for byte in set {
        if zeros >= 2 && *byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        out.push(*byte);
    }
    out
}

/// Bits from the highest of the first byte on. Past the end it's [`Error::Damaged`].
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Bits { bytes, at: 0 }
    }

    fn flag(&mut self) -> Result<bool, Error> {
        let byte = self.bytes.get(self.at / 8).ok_or(Error::Damaged)?;
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        Ok(bit == 1)
    }

    /// The next `n` of them as a number, 32 at most.
    fn take(&mut self, n: u32) -> Result<u32, Error> {
        (0..n).try_fold(0, |sum, _| Ok(sum << 1 | u32::from(self.flag()?)))
    }

    fn pass(&mut self, n: u32) -> Result<(), Error> {
        self.at += n as usize;
        match self.at <= self.bytes.len() * 8 {
            true => Ok(()),
            false => Err(Error::Damaged),
        }
    }

    /// A number written with as many zeros before it as it has bits after its first.
    fn number(&mut self) -> Result<u32, Error> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return Err(Error::Damaged);
            }
        }
        Ok((1 << zeros) - 1 + self.take(zeros)?)
    }

    /// One of H.264's lists of `count` weights, each told by how it differs from the last.
    fn pass_scaling(&mut self, count: u32) -> Result<(), Error> {
        let mut last = 8_i64;
        for _ in 0..count {
            let number = i64::from(self.number()?);
            // Up and down in turn: 1, -1, 2, -2.
            let change = if number % 2 == 1 {
                (number + 1) / 2
            } else {
                -number / 2
            };
            last = (last + change).rem_euclid(256);
            // The rest are as the one before.
            if last == 0 {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples;

    /// As x264, Apple's HEVC encoder and SVT-AV1 wrote them.
    #[test]
    fn the_size_is_as_encoders_write_it() {
        let small = b"\x67\x64\0\x1E\xAC\xD9\x40\xA0\x2F\xF9\x70\x11\0\0\x03\0\x01\0\0\x03\0\x3C\x0F\x16\x2D\x96";
        assert_eq!(h264(small), Ok((640, 368)));
        let large = b"\x67\x64\0\x1F\xAC\xD9\x40\x50\x05\xBB\x01\x10\0\0\x03\0\x10\0\0\x03\x03\xC0\xF1\x83\x19\x60";
        assert_eq!(h264(large), Ok((1280, 720)));
        let phone = b"\x42\x01\x01\x02\x20\0\0\x03\0\xB0\0\0\x03\0\0\x03\0\x3F\xA0\x05\x02\x01\x71\xF2\xB6\x20\x5E\xE4\x59\x14\xBF\xF2\xE7\xF1\x3F\xAC\x05\xA8\x10\x10\x48\x04";
        assert_eq!(hevc(phone), Ok((640, 368)));
        let film = b"\x02\0\0\x0D\x26\x27\xFB\x38\x05\xF0\0\x80";
        assert_eq!(av1(film), Ok((640, 360)));
    }

    #[test]
    fn any_size_is_read_and_none_past_the_end() {
        for (width, height) in [(16, 16), (1920, 1088), (4096, 2304), (16_384, 16_384)] {
            let sets = [
                (h264 as fn(&[u8]) -> _, samples::h264_set(width, height)),
                (hevc, samples::hevc_set(width, height)),
                (av1, samples::av1_head(width, height)),
            ];
            for (read, set) in sets {
                assert_eq!(read(&set), Ok((width, height)));
                for end in 0..6 {
                    assert_eq!(read(&set[..end]), Err(Error::Damaged), "{end}");
                }
            }
        }
        assert_eq!(h264(&[0; 64]), Err(Error::Damaged), "zeros without end");
    }

    /// Lists of weights, and a third colour plane of its own.
    #[test]
    fn a_set_with_everything_is_read() {
        let mut bits = samples::Writer::default();
        bits.put(8, 244)
            .put(16, 0x0028)
            .number(0)
            .number(3)
            .put(1, 0);
        bits.number(0).number(0).put(1, 0).put(1, 1);
        // The first: up by one, then down to zero, which ends it. No others.
        bits.put(1, 1).number(1).number(18).put(11, 0);
        bits.number(0).number(1).put(1, 0).number(0).number(0);
        bits.number(2).number(3).number(4).number(1).put(1, 0);
        // 120 by 34 blocks, of pairs of lines.
        bits.number(119).number(33).put(1, 0);
        let set = [&[0x67], &bits.done()[..]].concat();
        assert_eq!(h264(&set), Ok((1920, 1088)));
    }
}
