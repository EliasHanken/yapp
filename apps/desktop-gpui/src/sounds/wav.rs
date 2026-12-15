//! Reading our own sound files: 16-bit PCM WAV, mono, at [`RATE`]. Nothing else is
//! accepted, so there is no decoder to speak of: the samples are borrowed straight
//! from the bytes compiled into the app.

/// The sample rate every sound is made at (docs/design/sounds.md).
pub const RATE: u32 = 48_000;

/// Why a file isn't one of ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WavError {
    NotWav,
    /// Not 16-bit PCM mono at 48 kHz.
    Unsupported,
    NoData,
}

/// A sound's samples, as little-endian 16-bit PCM bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pcm<'a> {
    data: &'a [u8],
}

impl<'a> Pcm<'a> {
    pub fn len(&self) -> usize {
        self.data.len() / 2
    }

    /// Sample `i` in [-1, 1].
    pub fn sample(&self, i: usize) -> f32 {
        let b = &self.data[2 * i..2 * i + 2];
        f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0
    }
}

/// The samples of a WAV file, if it is 16-bit PCM mono at 48 kHz.
pub fn read(bytes: &[u8]) -> Result<Pcm<'_>, WavError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWav);
    }
    let mut format_ok = None;
    let mut rest = &bytes[12..];
    while rest.len() >= 8 {
        let id = &rest[0..4];
        let size = u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]) as usize;
        let body = rest.get(8..8 + size).ok_or(WavError::NotWav)?;
        match id {
            b"fmt " => format_ok = Some(is_ours(body)),
            b"data" => {
                return match format_ok {
                    Some(true) => Ok(Pcm {
                        data: &body[..body.len() & !1],
                    }),
                    Some(false) => Err(WavError::Unsupported),
                    None => Err(WavError::NotWav),
                };
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        let next = 8 + size + (size & 1);
        rest = rest.get(next..).unwrap_or_default();
    }
    Err(WavError::NoData)
}

/// PCM (format 1), one channel, 48 kHz, 16 bits.
fn is_ours(fmt: &[u8]) -> bool {
    if fmt.len() < 16 {
        return false;
    }
    let u16_at = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]);
    let rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    u16_at(0) == 1 && u16_at(2) == 1 && rate == RATE && u16_at(14) == 16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV file: `fmt` fields, optional chunks before the data, then the samples.
    fn file(
        channels: u16,
        rate: u32,
        bits: u16,
        extra: &[(&[u8; 4], &[u8])],
        samples: &[i16],
    ) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend(1u16.to_le_bytes());
        fmt.extend(channels.to_le_bytes());
        fmt.extend(rate.to_le_bytes());
        fmt.extend((rate * u32::from(channels) * u32::from(bits / 8)).to_le_bytes());
        fmt.extend((channels * bits / 8).to_le_bytes());
        fmt.extend(bits.to_le_bytes());
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut chunks = Vec::new();
        let mut chunk = |id: &[u8; 4], body: &[u8]| {
            chunks.extend(id);
            chunks.extend((body.len() as u32).to_le_bytes());
            chunks.extend(body);
            if body.len() % 2 == 1 {
                chunks.push(0);
            }
        };
        chunk(b"fmt ", &fmt);
        for (id, body) in extra {
            chunk(id, body);
        }
        chunk(b"data", &data);
        let mut out = b"RIFF".to_vec();
        out.extend((4 + chunks.len() as u32).to_le_bytes());
        out.extend(b"WAVE");
        out.extend(chunks);
        out
    }

    #[test]
    fn samples_come_out_scaled_to_plus_minus_one() {
        let bytes = file(1, RATE, 16, &[], &[0, 16384, -32768, 32767]);
        let pcm = read(&bytes).unwrap();
        assert_eq!(pcm.len(), 4);
        assert_eq!(pcm.sample(0), 0.0);
        assert_eq!(pcm.sample(1), 0.5);
        assert_eq!(pcm.sample(2), -1.0);
        assert!((pcm.sample(3) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn other_chunks_before_the_data_are_skipped_even_odd_sized_ones() {
        let bytes = file(1, RATE, 16, &[(b"LIST", b"abc"), (b"junk", b"")], &[7, 8]);
        let pcm = read(&bytes).unwrap();
        assert_eq!(pcm.len(), 2);
        assert_eq!(pcm.sample(1), 8.0 / 32768.0);
    }

    #[test]
    fn only_16_bit_mono_at_48_khz_is_ours() {
        assert_eq!(
            read(&file(2, RATE, 16, &[], &[0, 0])).unwrap_err(),
            WavError::Unsupported
        );
        assert_eq!(
            read(&file(1, 44_100, 16, &[], &[0])).unwrap_err(),
            WavError::Unsupported
        );
        assert_eq!(
            read(&file(1, RATE, 8, &[], &[0])).unwrap_err(),
            WavError::Unsupported
        );
    }

    #[test]
    fn anything_else_is_refused_without_panicking() {
        assert_eq!(read(b"").unwrap_err(), WavError::NotWav);
        assert_eq!(read(b"RIFF\0\0\0\0AVI ").unwrap_err(), WavError::NotWav);
        let mut cut = file(1, RATE, 16, &[], &[1, 2, 3]);
        cut.truncate(cut.len() - 3);
        assert_eq!(
            read(&cut).unwrap_err(),
            WavError::NotWav,
            "data shorter than it says"
        );
        let no_data = &file(1, RATE, 16, &[], &[])[..36];
        assert_eq!(read(no_data).unwrap_err(), WavError::NoData);
    }
}
