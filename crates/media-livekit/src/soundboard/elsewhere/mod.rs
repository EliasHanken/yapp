//! MP3 and Ogg Vorbis files, which symphonia decodes. Everything around its decoders is
//! kept small and ours, as the file may be a stranger's:
//! - tags are stepped over, never read, and Ogg pages go through our own reader;
//! - what would take much memory is refused before the decoder sees it ([`setup`]);
//! - the sound is counted as it is decoded, whatever the file says of its length;
//! - it runs on a thread of its own. A panic there is a damaged file, and one that takes
//!   too long is given up.

mod setup;

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use symphonia::core::audio::GenericAudioBufferRef;
use symphonia::core::codecs::audio::well_known::CODEC_ID_VORBIS;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader as _};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::packet::PacketRef;
use symphonia::core::units::{Duration as Units, Timestamp};
use symphonia::default::codecs::{MpaDecoder, VorbisDecoder};
use symphonia::default::formats::MpaReader;

use super::PCM;
use super::original::{NoSound, Original};
use super::wav::{MOST_CHANNELS, RATES};

/// The longest that reading may take. The longest file takes a second or two.
const MOST_TIME: Duration = Duration::from_secs(20);
/// The thread that a file is read on. Whoever waits for it hears of a panic there, so it's
/// no crash of the app.
pub const READING: &str = "yapp-reading";
/// The largest block a decoder gives at once, and more than an encoder adds at the ends.
const BLOCK: usize = 8_192;
/// How long Vorbis's first header is. The decoder reads the third from right behind it.
const FIRST: usize = 30;
/// How many more broken packets than good ones there may be on the way.
const MOST_BROKEN: usize = 100;

/// `file` from behind the ID3 tags it begins with. `None` if there are none, and nothing if
/// they are longer than the file.
pub(super) fn behind_tags(file: &[u8]) -> Option<&[u8]> {
    let mut rest = file;
    while let [b'I', b'D', b'3', _, _, flags, size @ ..] = rest {
        let Some((size, _)) = size.split_first_chunk::<4>() else {
            return Some(&[]);
        };
        // Seven bits to a byte.
        let size = size.iter().fold(0, |n, b| n << 7 | usize::from(b & 0x7F));
        let footer = if flags & 0x10 != 0 { 10 } else { 0 };
        rest = rest.get(10 + size + footer..).unwrap_or_default();
    }
    (rest.len() < file.len()).then_some(rest)
}

/// `file` without the tags at its end: ID3v1's is the very last, APEv2's come before it.
fn before_tags(file: &[u8]) -> &[u8] {
    let file = match file.split_last_chunk::<128>() {
        Some((before, [b'T', b'A', b'G', ..])) => before,
        _ => file,
    };
    let footer = file.last_chunk::<32>();
    let Some(footer) = footer.filter(|end| end.starts_with(b"APETAGEX")) else {
        return file;
    };
    let number = |at: usize| {
        let bytes = [0, 1, 2, 3].map(|i| footer[at + i]);
        u32::from_le_bytes(bytes) as usize
    };
    // The highest of its flags says that there's a header too, which its length leaves out.
    let header = if number(20) >> 31 == 1 { 32 } else { 0 };
    let before = file.len().checked_sub(number(12) + header);
    before.map_or(file, |before| &file[..before])
}

/// The sound of MP3 frames, wherever in `file` they begin.
pub(super) fn read_mp3(file: &[u8]) -> Result<Original, NoSound> {
    apart(before_tags(file), MOST_TIME, mp3)
}

/// The sound of an Ogg file whose first packet is Vorbis's.
pub(super) fn read_vorbis(file: &[u8]) -> Result<Original, NoSound> {
    apart(file, MOST_TIME, vorbis)
}

/// What `read` makes of `file` on a thread of its own, if it's done in `time`.
fn apart(
    file: &[u8],
    time: Duration,
    read: impl FnOnce(Vec<u8>, Instant) -> Result<Original, NoSound> + Send + 'static,
) -> Result<Original, NoSound> {
    let (tell, told) = sync_channel(1);
    let file = file.to_vec();
    let until = Instant::now() + time;
    thread::Builder::new()
        .name(READING.into())
        .spawn(move || {
            // No one may be waiting any more.
            let _ = tell.send(read(file, until));
        })
        .map_err(|e| NoSound::Codec(e.to_string()))?;
    // It looks at the clock itself and ends. This is for a decoder that never comes back.
    match told.recv_timeout(time + Duration::from_secs(1)) {
        Ok(read) => read,
        Err(RecvTimeoutError::Timeout) => Err(NoSound::TooSlow),
        Err(RecvTimeoutError::Disconnected) => Err(NoSound::Damaged),
    }
}

fn mp3(file: Vec<u8>, until: Instant) -> Result<Original, NoSound> {
    let broken = |_| match Instant::now() > until {
        true => NoSound::TooSlow,
        false => NoSound::Damaged,
    };
    let file = Box::new(UntilThen {
        file: Cursor::new(file),
        until,
    });
    let source = MediaSourceStream::new(file, Default::default());
    let mut reader = MpaReader::try_new(source, FormatOptions::default()).map_err(broken)?;
    let track = reader.tracks().first().ok_or(NoSound::Damaged)?;
    let codec = track.codec_params.as_ref().and_then(|c| c.audio());
    let codec = codec.ok_or(NoSound::Damaged)?;
    let rate = codec.sample_rate.ok_or(NoSound::Damaged)?;
    // What the encoder put before the sound, and how much there is, if its tag says so.
    let (delay, claimed) = (track.delay.unwrap_or(0) as usize, track.num_frames);
    // It would trust the tag.
    let options = AudioDecoderOptions::default().gapless(false);
    let mut decoder = MpaDecoder::try_new(codec, &options).map_err(broken)?;
    let mut taken = Taken::new(rate, until)?;
    while let Some(packet) = reader.next_packet().map_err(broken)? {
        taken.take(decoder.decode_ref(&packet.as_packet_ref()))?;
    }
    taken.finish(delay, claimed)
}

fn vorbis(file: Vec<u8>, until: Instant) -> Result<Original, NoSound> {
    // Its first header, which says the rate and the channels.
    let mut first = Vec::new();
    let mut sound = None;
    let claimed = yapp_ogg_opus::packets(&file, |packet| {
        let Some((decoder, taken)) = &mut sound else {
            match packet.first() {
                Some(1) if first.is_empty() && packet.len() == FIRST => {
                    first = packet.to_vec();
                }
                // Comments, a cover picture among them.
                Some(3) if !first.is_empty() => {}
                Some(5) if !first.is_empty() => {
                    // The very bytes that are checked are the decoder's.
                    let headers = [&first, packet].concat().into_boxed_slice();
                    let rate = rate_of(&headers)?;
                    setup::check(&headers).ok_or(NoSound::Damaged)?;
                    let mut codec = AudioCodecParameters::new();
                    codec.for_codec(CODEC_ID_VORBIS).with_extra_data(headers);
                    let decoder = VorbisDecoder::try_new(&codec, &AudioDecoderOptions::default());
                    let decoder = decoder.map_err(|_| NoSound::Damaged)?;
                    sound = Some((decoder, Taken::new(rate, until)?));
                }
                _ => return Err(NoSound::Damaged),
            }
            return Ok(());
        };
        let packet = PacketRef::new(0, Timestamp::ZERO, Units::ZERO, packet);
        taken.take(decoder.decode_ref(&packet))
    })?;
    let (_, taken) = sound.ok_or(NoSound::Damaged)?;
    taken.finish(0, Some(claimed))
}

/// The rate in Vorbis's first header, if that and its channels are some we take.
fn rate_of(headers: &[u8]) -> Result<u32, NoSound> {
    let Some([channels, rate @ ..]) = headers.get(11..16) else {
        return Err(NoSound::Damaged);
    };
    let rate = rate.try_into().map_or(0, u32::from_le_bytes);
    if !(1..=MOST_CHANNELS).contains(&usize::from(*channels)) || !RATES.contains(&rate) {
        return Err(NoSound::OtherVorbis);
    }
    Ok(rate)
}

/// What has been decoded so far, as one channel.
struct Taken {
    samples: Vec<i16>,
    rate: u32,
    good: usize,
    broken: usize,
    until: Instant,
    /// One packet's, all channels.
    frames: Vec<f32>,
}

impl Taken {
    fn new(rate: u32, until: Instant) -> Result<Taken, NoSound> {
        if !RATES.contains(&rate) {
            return Err(NoSound::Damaged);
        }
        Ok(Taken {
            samples: Vec::new(),
            rate,
            good: 0,
            broken: 0,
            until,
            frames: Vec::new(),
        })
    }

    /// Adds what came out of a packet. One that is broken is left out.
    fn take(&mut self, decoded: Result<GenericAudioBufferRef, Error>) -> Result<(), NoSound> {
        if Instant::now() > self.until {
            return Err(NoSound::TooSlow);
        }
        let Ok(decoded) = decoded else {
            self.broken += 1;
            return match self.broken > self.good + MOST_BROKEN {
                true => Err(NoSound::Damaged),
                false => Ok(()),
            };
        };
        self.good += 1;
        let channels = decoded.num_planes().max(1);
        decoded.copy_to_vec_interleaved(&mut self.frames);
        let frames = self.frames.chunks_exact(channels);
        let one = |frame: &[f32]| (frame.iter().sum::<f32>() / channels as f32 * PCM) as i16;
        self.samples.extend(frames.map(one));
        match self.samples.len() > self.most() + 2 * BLOCK {
            true => Err(NoSound::TooLong),
            false => Ok(()),
        }
    }

    /// How many samples the longest file has.
    fn most(&self) -> usize {
        Original::LONGEST.as_secs() as usize * self.rate as usize
    }

    /// The sound without the `delay` before it, and without what fills up its end if it's
    /// about as long as `claimed`: a file that says something else altogether is wrong, and
    /// one that says nothing at all doesn't know.
    fn finish(mut self, delay: usize, claimed: Option<u64>) -> Result<Original, NoSound> {
        if self.broken > self.good {
            return Err(NoSound::Damaged);
        }
        self.samples.drain(..delay.min(self.samples.len()));
        let claimed = claimed.filter(|n| *n > 0);
        let claimed = claimed.and_then(|n| usize::try_from(n).ok());
        let filled = claimed.and_then(|n| self.samples.len().checked_sub(n));
        if filled.is_some_and(|filled| filled < BLOCK) {
            self.samples.truncate(claimed.unwrap_or(usize::MAX));
        }
        if self.samples.len() > self.most() {
            return Err(NoSound::TooLong);
        }
        let sample = |at| (self.samples.get(at)).map_or(0.0, |s| f32::from(*s) / PCM);
        Ok(Original::of(self.samples.len(), self.rate, sample))
    }
}

/// A file that can't be read any more once it's `until`.
struct UntilThen {
    file: Cursor<Vec<u8>>,
    until: Instant,
}

impl Read for UntilThen {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if Instant::now() > self.until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.file.read(buf)
    }
}

impl Seek for UntilThen {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl MediaSource for UntilThen {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests;
