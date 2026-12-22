//! Ogg's checksum (RFC 3533, section 6): CRC-32 with the polynomial 0x04C11DB7, highest
//! bit first, starting at zero and not inverted. Not the CRC-32 of zip and PNG.

const TABLE: [u32; 256] = table();

const fn table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut crc = (byte as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            let carry = crc & 0x8000_0000 != 0;
            crc <<= 1;
            if carry {
                crc ^= 0x04C1_1DB7;
            }
            bit += 1;
        }
        table[byte] = crc;
        byte += 1;
    }
    table
}

/// The checksum of `parts`, one after the other.
pub(crate) fn checksum(parts: &[&[u8]]) -> u32 {
    (parts.iter().copied().flatten()).fold(0, |crc, byte| {
        (crc << 8) ^ TABLE[usize::from((crc >> 24) as u8 ^ byte)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalogued check value of CRC-32/CKSUM without its final inversion, less its
    /// different start: computed here bit by bit, the slow and obvious way.
    #[test]
    fn it_is_the_remainder_of_a_plain_long_division() {
        let slow = |bytes: &[u8]| {
            bytes.iter().fold(0_u32, |mut crc, byte| {
                crc ^= u32::from(*byte) << 24;
                for _ in 0..8 {
                    let carry = crc & 0x8000_0000 != 0;
                    crc = (crc << 1) ^ if carry { 0x04C1_1DB7 } else { 0 };
                }
                crc
            })
        };
        let text = b"123456789";
        assert_eq!(checksum(&[text]), slow(text));
        assert_eq!(checksum(&[&text[..4], &text[4..]]), slow(text));
        assert_eq!(checksum(&[]), 0);
    }
}
