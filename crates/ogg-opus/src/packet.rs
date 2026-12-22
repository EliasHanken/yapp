//! How long a packet plays, from its first two bytes (RFC 6716, section 3.1).

use crate::{Error, MAX_PACKET_BYTES, MAX_PACKET_SAMPLES};

/// The samples `packet` plays, at most [`MAX_PACKET_SAMPLES`].
pub(crate) fn samples(packet: &[u8]) -> Result<u64, Error> {
    if packet.len() > MAX_PACKET_BYTES {
        return Err(Error::Packet);
    }
    let first = *packet.first().ok_or(Error::Packet)?;
    let frames = match first & 0b11 {
        0 => 1,
        1 | 2 => 2,
        _ => usize::from(packet.get(1).ok_or(Error::Packet)? & 0b11_1111),
    };
    let samples = frames * frame_samples(first >> 3);
    match samples {
        1..=MAX_PACKET_SAMPLES => Ok(samples as u64),
        _ => Err(Error::Packet),
    }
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
}
