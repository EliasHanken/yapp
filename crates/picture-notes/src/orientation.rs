//! Which way up a picture is: the one thing kept from its EXIF, as a phone writes its
//! photos lying on their side and says here how to turn them.

/// The EXIF tag for it.
const TAG: u16 = 0x0112;
/// EXIF's type for a 16-bit number.
const SHORT: u16 = 3;

/// How to turn a picture: 2 to 8, as EXIF counts. 1, upright, needs no note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Orientation(u8);

impl Orientation {
    /// What the EXIF data `tiff` says; `None` if it's upright, or nothing readable.
    pub(crate) fn read(tiff: &[u8]) -> Option<Self> {
        let little = match tiff.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        let short = |at: usize| {
            let two = *tiff.get(at..)?.first_chunk()?;
            Some(match little {
                true => u16::from_le_bytes(two),
                false => u16::from_be_bytes(two),
            })
        };
        let long = |at: usize| {
            let four = *tiff.get(at..)?.first_chunk()?;
            Some(match little {
                true => u32::from_le_bytes(four),
                false => u32::from_be_bytes(four),
            })
        };
        let list = usize::try_from(long(4)?).ok()?;
        let count = usize::from(short(list)?);
        // At most 65,535 of them, and only as far as the bytes go.
        (0..count)
            .map(|i| list.checked_add(2 + 12 * i))
            .map_while(|at| at.filter(|at| at.checked_add(12).is_some_and(|e| e <= tiff.len())))
            .find(|at| short(*at) == Some(TAG))
            .filter(|at| short(at + 2) == Some(SHORT) && long(at + 4) == Some(1))
            .and_then(|at| short(at + 8))
            .and_then(|turn| u8::try_from(turn).ok())
            .filter(|turn| (2..=8).contains(turn))
            .map(Orientation)
    }

    /// EXIF data that says this and nothing else.
    pub(crate) fn as_exif(self) -> [u8; 26] {
        let mut tiff = *b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0";
        tiff[19] = self.0;
        tiff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        for turn in 2..=8 {
            let exif = Orientation(turn).as_exif();
            assert_eq!(Orientation::read(&exif), Some(Orientation(turn)));
        }
        for upright in [0, 1, 9, 255] {
            assert_eq!(Orientation::read(&Orientation(upright).as_exif()), None);
        }
    }

    #[test]
    fn either_byte_order_is_read() {
        let little = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        assert_eq!(Orientation::read(little), Some(Orientation(6)));
    }

    #[test]
    fn a_cut_off_or_odd_one_says_nothing() {
        let whole = Orientation(6).as_exif();
        for end in 0..22 {
            assert_eq!(Orientation::read(&whole[..end]), None, "cut at {end}");
        }
        let mut far = whole;
        far[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(Orientation::read(&far), None);
        let mut many = whole;
        many[8..10].copy_from_slice(&u16::MAX.to_be_bytes());
        many[11] = 0;
        assert_eq!(Orientation::read(&many), None);
    }
}
