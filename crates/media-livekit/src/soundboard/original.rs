//! A file someone picked to make a sound from: read here on their device, whatever it is,
//! and never sent. What is sent is one YAPP makes of the part they chose ([`Original::cut`]):
//! nothing else of the file is in it, neither its name nor what it says of itself.
//!
//! The file may be a stranger's. How large it is, how long it plays, its rate and its
//! channels are looked at before any of it is decoded.

use std::f64::consts::PI;
use std::time::Duration;

use livekit::webrtc::native::opus::{MAX_PACKET_SAMPLES, OpusDecoder, OpusEncoder, OpusError};
use yapp_ogg_opus::{Error as OggError, RATE, Recording, Writer};
use yapp_protocol::soundboard::LONGEST;

use crate::noise::resample::gcd;

use super::wav::Wav;
use super::{FADE_MS, PCM, elsewhere};

/// The bitrate of a sound, in bits a second.
const BITRATE: u32 = 64_000;
/// The most bytes one frame may take. All frames of the longest sound at this, and what the
/// file adds, stay under what the server takes.
const MOST_A_FRAME: usize = 240;
/// 20 ms.
const FRAME: usize = RATE as usize / 50;
/// The highest peak of what is encoded. How loud it plays is decided by whoever hears it.
const PEAK: f32 = 0.9;
/// More than this would only bring up noise.
const MOST_UP: f32 = 100.0;
/// Anything that never gets louder than this, 60 dB under full scale, is silence.
const SILENT: f32 = 0.001;

/// Why a file, or a part of it, can't become a sound: in words for whoever picked it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoSound {
    #[error("This file is too large. It can be 64 MB at most.")]
    TooLarge,
    #[error("This file plays for more than 5 minutes. Pick a shorter one.")]
    TooLong,
    #[error("This Ogg Opus file is in surround sound. Save it in stereo or mono.")]
    Surround,
    #[error("YAPP can't read this kind of Ogg Vorbis file. Save it in stereo or mono.")]
    OtherVorbis,
    #[error("This Ogg file is neither Vorbis nor Opus. Use a WAV or an MP3 file.")]
    OtherOgg,
    #[error("YAPP can't read this kind of WAV file. Save it as a usual 16-bit one.")]
    OtherWav,
    #[error("YAPP can't read this kind of file. Use a WAV, an MP3 or an Ogg file.")]
    OtherFile,
    #[error("This file is damaged, or not all of it is there.")]
    Damaged,
    #[error("Reading this file takes too long. Save it as a WAV file and pick that.")]
    TooSlow,
    #[error("There is no sound in this file.")]
    Empty,
    #[error("There is no sound in this part. Pick another.")]
    Silent,
    #[error("The sound couldn't be made: {0}")]
    Codec(String),
}

/// What is wrong with an Ogg file someone picked.
impl From<OggError> for NoSound {
    fn from(e: OggError) -> Self {
        match e {
            OggError::TooLong => NoSound::TooLong,
            OggError::Empty => NoSound::Empty,
            OggError::Channels(_) => NoSound::Surround,
            OggError::NotOpus | OggError::Header => NoSound::OtherOgg,
            _ => NoSound::Damaged,
        }
    }
}

impl From<OpusError> for NoSound {
    fn from(e: OpusError) -> Self {
        NoSound::Codec(e.to_string())
    }
}

/// The sound of such a file, as one channel at its own rate, or at 48 kHz if that's higher:
/// no more than 29 MB, however large the file was.
pub struct Original {
    samples: Vec<i16>,
    rate: u32,
}

impl Original {
    /// The largest file read: five minutes as sound cards record it.
    pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
    /// The longest one.
    pub const LONGEST: Duration = Duration::from_secs(5 * 60);
    /// The shortest part that can be cut out.
    pub const SHORTEST_CUT: Duration = Duration::from_millis(100);

    /// The sound in `file`: WAV, MP3, or Opus or Vorbis in Ogg. Takes a while for a long one.
    pub fn read(file: &[u8]) -> Result<Original, NoSound> {
        if file.len() as u64 > Self::MAX_BYTES {
            return Err(NoSound::TooLarge);
        }
        let original = match file {
            _ if Wav::is_one(file) => from_wav(file)?,
            _ if file.starts_with(b"OggS") => from_ogg(file)?,
            _ => from_mp3(file)?,
        };
        if original.length() < Self::SHORTEST_CUT {
            return Err(NoSound::Empty);
        }
        Ok(original)
    }

    /// `count` samples at `rate`, which `sample` gives.
    pub(super) fn of(count: usize, rate: u32, sample: impl Fn(usize) -> f32) -> Original {
        let stored = |s: f32| (s * PCM) as i16;
        if rate <= RATE {
            let samples = (0..count).map(|at| stored(sample(at))).collect();
            return Original { samples, rate };
        }
        let filter = Filter::new(rate);
        let count = count as u64 * u64::from(RATE) / u64::from(rate);
        let samples = filter.run(0, count as usize, sample).map(stored).collect();
        Original {
            samples,
            rate: RATE,
        }
    }

    pub fn length(&self) -> Duration {
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(self.rate))
    }

    /// How loud each of `parts` equally long parts gets, from 0 to 1, which is the loudest.
    pub fn waveform(&self, parts: usize) -> Vec<f32> {
        let (length, parts) = (self.samples.len(), parts.max(1));
        let peak = |i: usize| {
            let from = i * length / parts;
            let to = ((i + 1) * length / parts).max(from + 1).min(length);
            let part = self.samples.get(from..to).unwrap_or_default();
            part.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
        };
        let peaks: Vec<u16> = (0..parts).map(peak).collect();
        let loudest = f32::from(peaks.iter().copied().max().unwrap_or(0).max(1));
        peaks.iter().map(|p| f32::from(*p) / loudest).collect()
    }

    /// The part from `start` as a file for the soundboard. No longer than a sound may be,
    /// nor than there is.
    pub fn cut(&self, start: Duration, length: Duration) -> Result<Vec<u8>, NoSound> {
        let length = length.clamp(Self::SHORTEST_CUT, LONGEST);
        let start = start.min(self.length().saturating_sub(length));
        let mut sound = self.at_48_khz(start, length.min(self.length()));
        let peak = sound.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        if peak < SILENT {
            return Err(NoSound::Silent);
        }
        let gain = (PEAK / peak).min(MOST_UP);
        sound.iter_mut().for_each(|s| *s *= gain);
        fade_ends(&mut sound);
        encode(&sound)
    }

    /// The samples from `start` on, as many as play for `length`, at 48 kHz.
    fn at_48_khz(&self, start: Duration, length: Duration) -> Vec<f32> {
        let count = (length.as_secs_f64() * f64::from(RATE)).round() as usize;
        let first = (start.as_secs_f64() * f64::from(self.rate)).round() as usize;
        let sample = |at| self.samples.get(at).map_or(0.0, |s| f32::from(*s) / PCM);
        if self.rate == RATE {
            return (first..first + count).map(sample).collect();
        }
        let filter = Filter::new(self.rate);
        filter.run(first, count, sample).collect()
    }
}

/// Turns any rate into 48 kHz: a windowed sinc, worked out once for every place between two
/// samples that comes up.
/// [`Resampler`](crate::noise::resample::Resampler) does the same as a call goes on, for the
/// few rates that devices have.
struct Filter {
    /// `up` samples come out of every `down`.
    up: usize,
    down: usize,
    /// How many samples one comes from.
    taps: usize,
    /// `taps` for each place.
    weights: Vec<f32>,
}

impl Filter {
    /// `count` samples at 48 kHz of what begins at `first` in the original, whose samples
    /// `sample` gives: a block at a time, so that it's asked for each of them about once.
    fn run(
        &self,
        first: usize,
        count: usize,
        sample: impl Fn(usize) -> f32,
    ) -> impl Iterator<Item = f32> {
        const BLOCK: usize = 4_800;
        let place = move |i: usize| (first + i * self.down / self.up, i * self.down % self.up);
        (0..count).step_by(BLOCK).flat_map(move |start| {
            let last = count.min(start + BLOCK) - 1;
            let (from, to) = (place(start).0, place(last).0);
            // As many before the first as after the last. There's silence around it all.
            let around = (from + 1)..(to + 1 + self.taps);
            let around: Vec<f32> = around
                .map(|at| at.checked_sub(self.taps / 2).map_or(0.0, &sample))
                .collect();
            let one = |i: usize| {
                let (at, phase) = place(i);
                let weights = &self.weights[phase * self.taps..][..self.taps];
                product(&around[at - from..][..self.taps], weights)
            };
            (start..=last).map(one).collect::<Vec<f32>>()
        })
    }

    fn new(rate: u32) -> Filter {
        const HALF: f64 = 16.0;
        let shared = gcd(rate, RATE);
        let (up, down) = ((RATE / shared) as usize, (rate / shared) as usize);
        // What is above the lower rate's half would come back as something else.
        let cutoff = (f64::from(RATE) / f64::from(rate)).min(1.0) * 0.94;
        let half = (HALF / cutoff).ceil();
        let taps = 2 * half as usize;
        let weight = |phase: usize, tap: usize| {
            let x = tap as f64 - (half - 1.0) - phase as f64 / up as f64;
            let sinc = match x * cutoff * PI {
                0.0 => cutoff,
                x => cutoff * x.sin() / x,
            };
            // Blackman.
            let along = PI * x / half;
            let window = 0.42 + 0.5 * along.cos() + 0.08 * (2.0 * along).cos();
            (sinc * window) as f32
        };
        let places = (0..up).flat_map(|p| (0..taps).map(move |t| (p, t)));
        Filter {
            up,
            down,
            taps,
            weights: places.map(|(p, t)| weight(p, t)).collect(),
        }
    }
}

/// The sum of each of `a` by its `b`, eight at a time, which processors do at once.
fn product(a: &[f32], b: &[f32]) -> f32 {
    let ((a, a_rest), (b, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut sums = [0.0; 8];
    for (a, b) in a.iter().zip(b) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += a * b;
        }
    }
    let rest = a_rest.iter().zip(b_rest).map(|(a, b)| a * b);
    sums.into_iter().chain(rest).sum()
}

/// Cut out of the middle of something, it would click.
fn fade_ends(sound: &mut [f32]) {
    let length = (FADE_MS * RATE as f32 / 1_000.0) as usize;
    let gain = |i: usize| i as f32 / length as f32;
    for (i, sample) in sound.iter_mut().take(length).enumerate() {
        *sample *= gain(i);
    }
    for (i, sample) in sound.iter_mut().rev().take(length).enumerate() {
        *sample *= gain(i);
    }
}

fn encode(sound: &[f32]) -> Result<Vec<u8>, NoSound> {
    let mut encoder = OpusEncoder::new(BITRATE)?;
    let delay = encoder.lookahead()?;
    let mut pcm: Vec<i16> = sound.iter().map(|s| (s * PCM) as i16).collect();
    // The encoder is behind by its delay, and takes whole frames.
    let whole = (sound.len() + usize::from(delay)).next_multiple_of(FRAME);
    pcm.resize(whole, 0);
    let not_written = |e: OggError| NoSound::Codec(e.to_string());
    let mut file = Writer::new(delay);
    let mut packet = [0; MOST_A_FRAME];
    for frame in pcm.as_chunks::<FRAME>().0 {
        let size = encoder.encode(frame, &mut packet)?;
        file.push(&packet[..size]).map_err(not_written)?;
    }
    file.finish(sound.len() as u64).map_err(not_written)
}

fn from_wav(file: &[u8]) -> Result<Original, NoSound> {
    let wav = Wav::find(file)?;
    let rate = wav.rate;
    if wav.len() as u64 > Original::LONGEST.as_secs() * u64::from(rate) {
        return Err(NoSound::TooLong);
    }
    Ok(Original::of(wav.len(), rate, |at| wav.sample(at)))
}

/// Tags may come before it, and other formats have them too.
fn from_mp3(file: &[u8]) -> Result<Original, NoSound> {
    let sound = elsewhere::behind_tags(file);
    match sound.unwrap_or(file) {
        [b'f', b'L', b'a', b'C', ..] => Err(NoSound::OtherFile),
        // AAC, whose layer is 0.
        [0xFF, second, ..] if second & 0xF6 == 0xF0 => Err(NoSound::OtherFile),
        rest if sound.is_some() || is_mp3(rest) => elsewhere::read_mp3(rest),
        _ => Err(NoSound::OtherFile),
    }
}

fn from_ogg(file: &[u8]) -> Result<Original, NoSound> {
    if is_vorbis(file) {
        return elsewhere::read_vorbis(file);
    }
    let recording = Recording::read_from_elsewhere(file, Original::LONGEST)?;
    // Two channels come out as one.
    let mut decoder = OpusDecoder::new()?;
    let mut decoded = [0; MAX_PACKET_SAMPLES];
    let mut samples = Vec::new();
    let mut skip = usize::from(recording.pre_skip());
    for packet in recording.packets() {
        let count = (decoder.decode(packet, &mut decoded)).map_err(|_| NoSound::Damaged)?;
        let skipped = skip.min(count);
        skip -= skipped;
        samples.extend_from_slice(&decoded[skipped..count]);
    }
    samples.truncate(recording.samples() as usize);
    Ok(Original {
        samples,
        rate: RATE,
    })
}

/// What a file's first page begins with, behind the page's own 27 bytes and its table.
fn is_vorbis(ogg: &[u8]) -> bool {
    let table = usize::from(ogg.get(26).copied().unwrap_or(0));
    ogg.get(27 + table..)
        .is_some_and(|page| page.starts_with(b"\x01vorbis"))
}

/// Begins with an MP3 frame: eleven bits set, a version, and layer III. Text in UTF-16
/// begins much the same, and says another layer.
fn is_mp3(file: &[u8]) -> bool {
    let frame = |second: u8| second & 0xE6 == 0xE2 && second & 0x18 != 0x08;
    matches!(file, [0xFF, second, ..] if frame(*second))
}
