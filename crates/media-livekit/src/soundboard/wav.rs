//! Reading a WAV file, which may be anyone's: where its sound is and in what form, and that
//! as one channel. Nothing it says of itself is believed beyond the bytes that are there.

use std::ops::RangeInclusive;

use super::original::NoSound;

/// What sound cards and programs use.
pub(super) const RATES: RangeInclusive<u32> = 8_000..=192_000;
/// Up to 7.1.
pub(super) const MOST_CHANNELS: usize = 8;

const PCM: u16 = 1;
const FLOAT: u16 = 3;
/// The form is said further on, for more than two channels or 16 bits.
const EXTENSIBLE: u16 = 0xFFFE;

/// The form of one channel's sample.
#[derive(Debug, Clone, Copy)]
enum Form {
    U8,
    I16,
    I24,
    I32,
    F32,
}

impl Form {
    fn bytes(self) -> usize {
        match self {
            Form::U8 => 1,
            Form::I16 => 2,
            Form::I24 => 3,
            Form::I32 | Form::F32 => 4,
        }
    }

    /// The sample in `bytes`, from -1 to 1. Without a number in it, silence.
    fn read(self, bytes: &[u8]) -> f32 {
        match (self, bytes) {
            (Form::U8, &[a]) => (f32::from(a) - 128.0) / 128.0,
            (Form::I16, &[a, b]) => f32::from(i16::from_le_bytes([a, b])) / 32_768.0,
            // The lowest byte is far under what is kept.
            (Form::I24, &[_, a, b]) | (Form::I32, &[_, _, a, b]) => {
                f32::from(i16::from_le_bytes([a, b])) / 32_768.0
            }
            (Form::F32, &[a, b, c, d]) => {
                let sample = f32::from_le_bytes([a, b, c, d]);
                if sample.is_finite() {
                    sample.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            }
            _ => 0.0,
        }
    }
}

/// The sound in a WAV file.
pub(super) struct Wav<'a> {
    pub(super) rate: u32,
    form: Form,
    channels: usize,
    data: &'a [u8],
}

impl<'a> Wav<'a> {
    pub(super) fn is_one(bytes: &[u8]) -> bool {
        bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE")
    }

    /// Finds it, without reading it yet.
    pub(super) fn find(bytes: &'a [u8]) -> Result<Wav<'a>, NoSound> {
        let mut rest = bytes.get(12..).ok_or(NoSound::Damaged)?;
        let mut format = None;
        // Each turn takes at least the eight bytes of a chunk's name and size.
        while let Some((head, body)) = rest.split_at_checked(8) {
            let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
            // Programs that write as they record may never have filled in the size.
            let unsaid = size == 0 && head.starts_with(b"data");
            let chunk = body.get(..size).filter(|_| !unsaid).unwrap_or(body);
            match &head[..4] {
                b"fmt " => format = Some(read_format(chunk)?),
                b"data" => {
                    let (form, channels, rate) = format.ok_or(NoSound::Damaged)?;
                    return Ok(Wav {
                        rate,
                        form,
                        channels,
                        data: chunk,
                    });
                }
                _ => {}
            }
            // Chunks start at even places.
            let next = size.saturating_add(size % 2);
            rest = body.get(next..).unwrap_or_default();
        }
        Err(NoSound::Damaged)
    }

    /// How many samples each channel has.
    pub(super) fn len(&self) -> usize {
        self.data.len() / (self.form.bytes() * self.channels)
    }

    /// Sample `at`, all its channels as one: silence past its end.
    pub(super) fn sample(&self, at: usize) -> f32 {
        let size = self.form.bytes();
        let frame = size * self.channels;
        let from = at.saturating_mul(frame);
        let bytes = self.data.get(from..from.saturating_add(frame));
        let channels = bytes.unwrap_or_default().chunks_exact(size);
        channels.map(|s| self.form.read(s)).sum::<f32>() / self.channels as f32
    }
}

fn read_format(chunk: &[u8]) -> Result<(Form, usize, u32), NoSound> {
    let short = |at: usize| -> Result<u16, NoSound> {
        let bytes = chunk.get(at..at + 2).ok_or(NoSound::Damaged)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    };
    let kind = match short(0)? {
        EXTENSIBLE => short(24)?,
        kind => kind,
    };
    let channels = usize::from(short(2)?);
    let rate = u32::from(short(4)?) | u32::from(short(6)?) << 16;
    let (frame, bits) = (usize::from(short(12)?), short(14)?);
    let form = match (kind, bits) {
        (PCM, 8) => Form::U8,
        (PCM, 16) => Form::I16,
        (PCM, 24) => Form::I24,
        (PCM, 32) => Form::I32,
        (FLOAT, 32) => Form::F32,
        _ => return Err(NoSound::OtherWav),
    };
    if !(1..=MOST_CHANNELS).contains(&channels) || !RATES.contains(&rate) {
        return Err(NoSound::OtherWav);
    }
    if frame != form.bytes() * channels {
        return Err(NoSound::Damaged);
    }
    Ok((form, channels, rate))
}
