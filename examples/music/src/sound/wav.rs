//! WAV files: whole numbers of 16 or 24 bits, or fractions of 32.

use std::io::{Read, copy, sink};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};

use super::{RATES, Reader};

/// How many moments are read at once.
const BLOCK: usize = 4_096;
/// Longer than any real description of the format.
const LONGEST_FORMAT: u32 = 1_024;

pub struct Wav<R> {
    file: R,
    format: Format,
    /// How many bytes of sound are left, and how many there were.
    left: u64,
    all: u64,
}

#[derive(Clone, Copy)]
struct Format {
    kind: Kind,
    channels: usize,
    rate: u32,
}

#[derive(Clone, Copy)]
enum Kind {
    Whole16,
    Whole24,
    Fraction,
}

impl Kind {
    fn bytes(self) -> usize {
        match self {
            Kind::Whole16 => 2,
            Kind::Whole24 => 3,
            Kind::Fraction => 4,
        }
    }

    /// One sample, from -1 to 1.
    fn sample(self, bytes: &[u8]) -> f32 {
        match (self, bytes) {
            (Kind::Whole16, &[a, b]) => f32::from(i16::from_le_bytes([a, b])) / 32_768.0,
            (Kind::Whole24, &[a, b, c]) => {
                (i32::from_le_bytes([0, a, b, c]) >> 8) as f32 / 8_388_608.0
            }
            (Kind::Fraction, &[a, b, c, d]) => {
                let sample = f32::from_le_bytes([a, b, c, d]);
                if sample.is_finite() { sample } else { 0.0 }
            }
            _ => 0.0,
        }
    }
}

impl<R: Read> Wav<R> {
    /// Reads up to where the sound begins.
    pub fn new(mut file: R) -> Result<Wav<R>> {
        let mut head = [0; 12];
        file.read_exact(&mut head)?;
        ensure!(
            &head[..4] == b"RIFF" && &head[8..] == b"WAVE",
            "no WAV file"
        );
        let mut format = None;
        loop {
            let mut part = [0; 8];
            file.read_exact(&mut part).context("no sound in it")?;
            let [n @ .., a, b, c, d] = part;
            let size = u32::from_le_bytes([a, b, c, d]);
            match &n {
                b"data" => {
                    let format: Format = format.context("it doesn't say what it is")?;
                    let (left, all) = (u64::from(size), u64::from(size));
                    return Ok(Wav {
                        file,
                        format,
                        left,
                        all,
                    });
                }
                b"fmt " => {
                    ensure!(size <= LONGEST_FORMAT, "it's damaged");
                    let mut bytes = vec![0; size as usize];
                    file.read_exact(&mut bytes)?;
                    format = Some(Format::read(&bytes)?);
                    skip(&mut file, size % 2)?;
                }
                // A cover, a comment. Each part begins at an even place.
                _ => skip(&mut file, size.saturating_add(size % 2))?,
            }
        }
    }

    fn moment(&self) -> usize {
        self.format.channels * self.format.kind.bytes()
    }
}

impl Format {
    fn read(bytes: &[u8]) -> Result<Format> {
        let two = |at: usize| Some(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
        let short = "it's damaged";
        let (low, high) = (two(4).context(short)?, two(6).context(short)?);
        let (rate, bits) = (u32::from(high) << 16 | u32::from(low), two(14));
        // The newer way to write it has the kind further back.
        let kind = match two(0) {
            Some(0xFFFE) => two(24),
            kind => kind,
        };
        let kind = match (kind, bits) {
            (Some(1), Some(16)) => Kind::Whole16,
            (Some(1), Some(24)) => Kind::Whole24,
            (Some(3), Some(32)) => Kind::Fraction,
            _ => bail!("a kind of WAV that isn't read"),
        };
        let channels = usize::from(two(2).context(short)?);
        ensure!((1..=8).contains(&channels), "{channels} channels");
        ensure!(RATES.contains(&rate), "{rate} samples a second");
        Ok(Format {
            kind,
            channels,
            rate,
        })
    }
}

fn skip(file: &mut impl Read, bytes: u32) -> Result<()> {
    copy(&mut file.take(bytes.into()), &mut sink())?;
    Ok(())
}

impl<R: Read> Reader for Wav<R> {
    fn rate(&self) -> u32 {
        self.format.rate
    }

    fn length(&self) -> Option<Duration> {
        let moments = self.all / self.moment() as u64;
        Some(Duration::from_secs_f64(
            moments as f64 / f64::from(self.format.rate),
        ))
    }

    fn read(&mut self, to: &mut Vec<f32>) -> Result<bool> {
        let (kind, moment) = (self.format.kind, self.moment());
        let mut bytes = Vec::new();
        let some = self.left.min((BLOCK * moment) as u64);
        // One that was cut off plays what's there.
        let read = (&mut self.file).take(some).read_to_end(&mut bytes)?;
        self.left -= read as u64;
        for moment in bytes.chunks_exact(moment) {
            let mut samples = moment.chunks_exact(kind.bytes()).map(|b| kind.sample(b));
            let left = samples.next().unwrap_or(0.0);
            // Of more than two, the first two are the front ones.
            to.extend([left, samples.next().unwrap_or(left)]);
        }
        Ok(read > 0 && self.left > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(kind: u16, channels: u16, bits: u16, sound: &[u8]) -> Vec<u8> {
        let mut file = b"RIFF\0\0\0\0WAVE".to_vec();
        // A comment of an odd length first.
        file.extend(b"LIST\x03\0\0\0abc\0fmt \x10\0\0\0");
        file.extend([kind, channels].map(u16::to_le_bytes).as_flattened());
        file.extend(48_000_u32.to_le_bytes());
        file.extend([0; 6]);
        file.extend(bits.to_le_bytes());
        file.extend(b"data");
        file.extend((sound.len() as u32).to_le_bytes());
        file.extend(sound);
        file
    }

    fn read(file: &[u8]) -> Result<Vec<f32>> {
        let (mut wav, mut samples) = (Wav::new(file)?, Vec::new());
        while wav.read(&mut samples)? {}
        Ok(samples)
    }

    #[test]
    fn each_kind_comes_out_the_same() {
        let whole = [0_i16, 16_384].map(i16::to_le_bytes);
        let fraction = [0_f32, 0.5].map(f32::to_le_bytes);
        assert_eq!(
            read(&file(1, 2, 16, whole.as_flattened())).unwrap(),
            [0.0, 0.5]
        );
        assert_eq!(
            read(&file(1, 2, 24, &[0, 0, 0, 0, 0, 0x40])).unwrap(),
            [0.0, 0.5]
        );
        assert_eq!(
            read(&file(3, 2, 32, fraction.as_flattened())).unwrap(),
            [0.0, 0.5]
        );
        // One channel is for both ears.
        let mono = read(&file(1, 1, 16, whole.as_flattened())).unwrap();
        assert_eq!(mono, [0.0, 0.0, 0.5, 0.5]);
    }

    #[test]
    fn a_damaged_file_is_an_error_or_shorter_and_never_a_panic() {
        let good = file(1, 2, 16, &[1; 4_000]);
        for end in 0..good.len() {
            if let Ok(samples) = read(&good[..end]) {
                assert!(samples.len() <= 2_000);
            }
        }
        for (kind, channels, bits) in [(2, 2, 16), (1, 0, 16), (1, 99, 16), (1, 2, 12)] {
            assert!(read(&file(kind, channels, bits, &[0; 8])).is_err());
        }
    }
}
