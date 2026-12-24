//! How much memory Vorbis's third header asks for, before a decoder gives it any. A few
//! hundred bytes can describe codebooks that take gigabytes once written out; those of real
//! encoders have some ten thousand entries in all. [Vorbis I, section 3.2.1].
//!
//! [Vorbis I, section 3.2.1]: https://xiph.org/vorbis/doc/Vorbis_I_spec.html#x1-510003.2

/// The most entries of all codebooks together, and the most numbers in them.
const MOST_ENTRIES: u32 = 128 * 1024;
const MOST_NUMBERS: u32 = 4 * 1024 * 1024;

/// `None` if the codebooks in `headers` are too large, or aren't any. These are the first
/// header and the third, as the decoder gets them.
pub(super) fn check(headers: &[u8]) -> Option<()> {
    let mut bits = Bits {
        bytes: headers.get(super::FIRST..)?.strip_prefix(b"\x05vorbis")?,
        at: 0,
    };
    let (mut all_entries, mut all_numbers) = (0_u32, 0_u32);
    for _ in 0..=bits.next(8)? {
        let (0x56_43_42, dimensions, entries) = (bits.next(24)?, bits.next(16)?, bits.next(24)?)
        else {
            return None;
        };
        let numbers = entries.checked_mul(dimensions)?;
        all_entries = all_entries.checked_add(entries)?;
        all_numbers = all_numbers.checked_add(numbers)?;
        if dimensions == 0 || all_entries > MOST_ENTRIES || all_numbers > MOST_NUMBERS {
            return None;
        }
        skip_lengths(&mut bits, entries)?;
        let multiplicands = match bits.next(4)? {
            0 => continue,
            1 => root(entries, dimensions)?,
            2 => numbers,
            _ => return None,
        };
        // The smallest number and the step.
        bits.skip(64);
        let size = bits.next(4)? + 1;
        bits.skip(1 + multiplicands as usize * size as usize);
    }
    Some(())
}

/// The lengths of the entries' codes: in order, or one after the other.
fn skip_lengths(bits: &mut Bits, entries: u32) -> Option<()> {
    if bits.next(1)? == 1 {
        bits.skip(5);
        let mut left = entries;
        while left > 0 {
            left = left.checked_sub(bits.next(u32::BITS - left.leading_zeros())?)?;
        }
    } else if bits.next(1)? == 1 {
        for _ in 0..entries {
            if bits.next(1)? == 1 {
                bits.skip(5);
            }
        }
    } else {
        bits.skip(5 * entries as usize);
    }
    Some(())
}

/// The largest number whose `power` is no more than `entries`. The decoder works it out with
/// fractions. `None` where that comes to something else: it would read on elsewhere.
fn root(entries: u32, power: u32) -> Option<u32> {
    let fits = |n: &u32| n.checked_pow(power).is_some_and(|all| all <= entries);
    let root = (1..).take_while(fits).count() as u32;
    let decoders = (entries as f32).powf(1.0 / power as f32).floor() as u32;
    (root == decoders).then_some(root)
}

/// Reads bits, the lowest of each byte first.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next `count` of them, up to 24.
    fn next(&mut self, count: u32) -> Option<u32> {
        let byte = |i: usize| self.bytes.get(self.at / 8 + i).copied();
        let bytes = [0, 1, 2, 3].map(|i| byte(i).unwrap_or(0));
        let bits = u32::from_le_bytes(bytes) >> (self.at % 8);
        self.at += count as usize;
        (self.at <= self.bytes.len() * 8).then_some(bits & ((1 << count) - 1))
    }

    fn skip(&mut self, count: usize) {
        self.at += count;
    }
}
