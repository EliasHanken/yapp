//! MP3, from a file or from a station. Its bytes may be a stranger's: broken pieces are left
//! out, and too many end it.

use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use symphonia::core::codecs::audio::{AudioDecoder as _, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader as _};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::packet::Packet;
use symphonia::default::codecs::MpaDecoder;
use symphonia::default::formats::MpaReader;

use super::{RATES, Reader};

/// How many broken pieces there may be in a row.
const MOST_BROKEN: usize = 50;

pub struct Mp3 {
    reader: MpaReader<'static>,
    decoder: MpaDecoder,
    /// Read to learn how long it is, and not played yet.
    first: Option<Packet>,
    rate: u32,
    length: Option<Duration>,
    broken: usize,
    /// Of one piece, all channels.
    samples: Vec<f32>,
}

impl Mp3 {
    /// The song in `file`.
    pub fn of_file(mut file: impl Read + Seek + Send + Sync + 'static) -> Result<Mp3> {
        let begins = behind_tags(&mut file)?;
        let bytes = file.seek(SeekFrom::End(0))?.saturating_sub(begins);
        file.seek(SeekFrom::Start(begins))?;
        let mut song = Mp3::new(file)?;
        if song.length.is_none()
            && let Some(first) = &song.first
            && !first.data.is_empty()
        {
            // Nothing says how long it is. All pieces of such a file are about as large.
            let pieces = bytes as f64 / first.data.len() as f64;
            let seconds = pieces * first.dur.get() as f64 / f64::from(song.rate);
            song.length = Duration::try_from_secs_f64(seconds).ok();
        }
        Ok(song)
    }

    /// Whatever comes from `source`, wherever in it a piece begins.
    pub fn new(source: impl Read + Send + Sync + 'static) -> Result<Mp3> {
        let source = MediaSourceStream::new(Box::new(Forward(source)), Default::default());
        let mut reader = MpaReader::try_new(source, FormatOptions::default())?;
        let track = reader.tracks().first().context("no sound in it")?;
        let codec = track.codec_params.as_ref().and_then(|codec| codec.audio());
        let codec = codec.context("no sound in it")?;
        let rate = codec.sample_rate.context("it doesn't say its rate")?;
        ensure!(RATES.contains(&rate), "{rate} samples a second");
        let seconds = track.num_frames.map(|n| n as f64 / f64::from(rate));
        let length = seconds.and_then(|s| Duration::try_from_secs_f64(s).ok());
        let decoder = MpaDecoder::try_new(codec, &AudioDecoderOptions::default())?;
        let first = reader.next_packet()?;
        Ok(Mp3 {
            reader,
            decoder,
            first,
            rate,
            length,
            broken: 0,
            samples: Vec::new(),
        })
    }
}

impl Reader for Mp3 {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn length(&self) -> Option<Duration> {
        self.length
    }

    fn read(&mut self, to: &mut Vec<f32>) -> Result<bool> {
        let packet = match self.first.take() {
            Some(first) => Some(first),
            None => match self.reader.next_packet() {
                Ok(packet) => packet,
                // It was cut off.
                Err(Error::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => None,
                Err(e) => return Err(e.into()),
            },
        };
        let Some(packet) = packet else {
            return Ok(false);
        };
        let decoded = match self.decoder.decode_ref(&packet.as_packet_ref()) {
            // It changed on the way, which a file or a station never does by itself.
            Ok(decoded) if decoded.spec().rate() == self.rate => decoded,
            _ => {
                self.broken += 1;
                ensure!(self.broken <= MOST_BROKEN, "too much of it is broken");
                return Ok(true);
            }
        };
        self.broken = 0;
        let channels = decoded.num_planes().max(1);
        decoded.copy_to_vec_interleaved(&mut self.samples);
        for moment in self.samples.chunks_exact(channels) {
            to.extend([moment[0], moment[channels.min(2) - 1]]);
        }
        Ok(true)
    }
}

/// Where the sound begins: behind the ID3 tags. A cover in them may look like sound.
fn behind_tags(file: &mut (impl Read + Seek)) -> Result<u64> {
    let mut at = 0;
    loop {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; 10];
        match file.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(at),
            Err(e) => return Err(e.into()),
        }
        let [b'I', b'D', b'3', _, _, flags, size @ ..] = head else {
            return Ok(at);
        };
        // Seven bits to a byte.
        let size = size.iter().fold(0, |n, b| n << 7 | u64::from(b & 0x7F));
        let footer = if flags & 0x10 != 0 { 10 } else { 0 };
        at += 10 + size + footer;
    }
}

/// Bytes that only come once.
struct Forward<R>(R);

impl<R: Read> Read for Forward<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl<R> Seek for Forward<R> {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl<R: Read + Send + Sync> MediaSource for Forward<R> {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const SONG: &[u8] =
        include_bytes!("../../../../crates/media-livekit/src/soundboard/samples/plain.mp3");

    #[test]
    fn a_cover_before_the_song_is_stepped_over() {
        let mut file = b"ID3\x04\0\0\0\0\x07\x68".to_vec();
        file.extend(&SONG[..1_000]);
        file.extend(SONG);
        assert_eq!(behind_tags(&mut Cursor::new(file)).unwrap(), 1_010);
    }

    #[test]
    fn a_song_cut_off_or_broken_ends_without_a_panic() {
        for end in (0..SONG.len()).step_by(97) {
            let mut bytes = SONG.to_vec();
            bytes.truncate(end);
            if let Some(byte) = bytes.get_mut(end / 2) {
                *byte ^= 0xFF;
            }
            let Ok(mut song) = Mp3::of_file(Cursor::new(bytes)) else {
                continue;
            };
            let mut samples = Vec::new();
            while song.read(&mut samples).unwrap_or(false) {}
            assert!(samples.len() < 250_000);
        }
    }
}
