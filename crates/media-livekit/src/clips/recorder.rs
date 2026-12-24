//! Recording: the microphone as a call sends it (its noise suppression and volume), into
//! an Ogg Opus file.
//!
//! Two sides. The [`MonitorFeed`] runs that chain on the microphone's audio thread, as it
//! does for "Test my mic". The [`Recorder`] takes what came out, on a thread of its
//! owner's, and encodes it. A lock-free queue of a second sits between them.

use std::time::Duration;

use livekit::webrtc::native::opus::OpusEncoder;
use yapp_client_core::call::VoiceSetup;
use yapp_ogg_opus::{RATE, Writer};
use yapp_protocol::voice_messages::{LONGEST, Waveform};

use super::{FRAME, PCM};
use crate::noise::monitor::{Monitor, MonitorFeed, monitor_queue};

/// Good for speech, at 245 KB a minute.
const BITRATE: u32 = 32_000;
/// Room for a packet of [`FRAME`] at any bitrate libopus has.
const PACKET_BYTES: usize = 1_500;
/// The most samples a voice message has.
const MOST: u64 = LONGEST.as_secs() * RATE as u64;
/// A part this loud (of 1) or more fills the drawing; a recording quieter than this
/// throughout is drawn low, so that a silent room doesn't look like speech.
const QUIET: f32 = 0.02;

/// A recording under way.
pub struct Recorder {
    chain: Monitor,
    heard: rtrb::Consumer<f32>,
    encoder: OpusEncoder,
    /// The encoder's delay, which the file says to skip.
    delay: u16,
    file: Writer,
    /// The frame being gathered.
    frame: Vec<i16>,
    /// The samples in the packets so far, all of them recorded.
    encoded: u64,
    /// How loud each packet's sound was, from 0 to 1.
    loudness: Vec<f32>,
    /// How much longer each packet takes, on a computer that's too slow.
    #[cfg(any(test, feature = "testing"))]
    slowed: Duration,
    #[cfg(any(test, feature = "testing"))]
    line_fails: bool,
}

/// A finished recording.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// The whole Ogg Opus file.
    pub file: Vec<u8>,
    pub length: Duration,
    pub waveform: Waveform,
}

/// A recording from a microphone at `mic_rate` as `setup` says. Give the feed what the
/// microphone hears, and [`Recorder::take`] what it leaves several times a second.
/// Refused if the microphone's rate can't be turned into 48 kHz.
pub fn recorder(
    setup: impl Into<VoiceSetup>,
    mic_rate: u32,
) -> Result<(Recorder, MonitorFeed), String> {
    let (chain, feed, heard) = monitor_queue(setup.into(), mic_rate, RATE)?;
    let mut encoder = OpusEncoder::new(BITRATE).map_err(|e| e.to_string())?;
    let delay = encoder.lookahead().map_err(|e| e.to_string())?;
    let recorder = Recorder {
        chain,
        heard,
        encoder,
        delay,
        file: Writer::new(delay),
        frame: Vec::with_capacity(FRAME),
        encoded: 0,
        loudness: Vec::new(),
        #[cfg(any(test, feature = "testing"))]
        slowed: Duration::ZERO,
        #[cfg(any(test, feature = "testing"))]
        line_fails: false,
    };
    Ok((recorder, feed))
}

impl Recorder {
    /// Encode what was heard since the last time, up to the longest a voice message may
    /// be; what comes after that is dropped.
    pub fn take(&mut self) -> Result<(), String> {
        self.chain.tick();
        // Only what's there by now: this would never return where sound comes in faster
        // than it's encoded.
        for _ in 0..self.heard.slots() {
            let Ok(sample) = self.heard.pop() else {
                break;
            };
            if self.is_full() {
                continue;
            }
            let sample = (sample * PCM).round().clamp(-PCM, PCM - 1.0);
            self.frame.push(sample as i16);
            if self.frame.len() == FRAME {
                self.loudness.push(loudness(&self.frame));
                self.encode()?;
                self.encoded += FRAME as u64;
            }
        }
        Ok(())
    }

    /// As if `length` had been recorded already, all of it silence, for an app's tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn pretend_recorded(&mut self, length: Duration) -> Result<(), String> {
        let mut packet = [0; PACKET_BYTES];
        let size = (self.encoder)
            .encode(&[0; FRAME], &mut packet)
            .map_err(|e| e.to_string())?;
        let samples = length.as_secs() * u64::from(RATE);
        for _ in 0..samples / FRAME as u64 {
            self.loudness.push(0.0);
            self.file.push(&packet[..size]).map_err(|e| e.to_string())?;
            self.encoded += FRAME as u64;
        }
        Ok(())
    }

    /// As if encoding each packet's 20 ms took `longer`, for an app's tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn pretend_slow(&mut self, longer: Duration) {
        self.slowed = longer;
    }

    /// How long it is so far.
    pub fn length(&self) -> Duration {
        Duration::from_micros(self.samples() * 1_000_000 / u64::from(RATE))
    }

    /// Whether only silence is recorded, as the line you set failed.
    pub fn is_silenced(&self) -> bool {
        #[cfg(any(test, feature = "testing"))]
        if self.line_fails {
            return true;
        }
        self.chain.is_silenced()
    }

    /// As if the line you set had failed, for an app's tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn pretend_line_fails(&mut self) {
        self.line_fails = true;
    }

    /// It's as long as a voice message may be: nothing more is recorded.
    pub fn is_full(&self) -> bool {
        self.samples() >= MOST
    }

    fn samples(&self) -> u64 {
        self.encoded + self.frame.len() as u64
    }

    /// The recording up to now; `None` if there's no sound in it, not even a sample.
    pub fn finish(mut self) -> Result<Option<Recorded>, String> {
        self.take()?;
        let (samples, length) = (self.samples(), self.length());
        if samples == 0 {
            return Ok(None);
        }
        if !self.frame.is_empty() {
            self.loudness.push(loudness(&self.frame));
        }
        // Silence after the end pushes the last of the sound out of the encoder.
        let whole = (samples + u64::from(self.delay)).next_multiple_of(FRAME as u64);
        let mut left = whole - self.encoded;
        while left > 0 {
            self.frame.resize(FRAME, 0);
            self.encode()?;
            left -= FRAME as u64;
        }
        let waveform = waveform(&self.loudness);
        let file = self.file.finish(samples).map_err(|e| e.to_string())?;
        Ok(Some(Recorded {
            file,
            length,
            waveform,
        }))
    }

    /// The gathered frame, into a packet of the file.
    fn encode(&mut self) -> Result<(), String> {
        #[cfg(any(test, feature = "testing"))]
        std::thread::sleep(self.slowed);
        let mut packet = [0; PACKET_BYTES];
        let size = (self.encoder)
            .encode(&self.frame, &mut packet)
            .map_err(|e| e.to_string())?;
        self.frame.clear();
        self.file.push(&packet[..size]).map_err(|e| e.to_string())
    }
}

/// How loud `pcm` is on average, from 0 to 1.
fn loudness(pcm: &[i16]) -> f32 {
    let power: f32 = pcm.iter().map(|s| (f32::from(*s) / PCM).powi(2)).sum();
    (power / pcm.len() as f32).sqrt()
}

/// The drawing of a recording whose packets were this loud: each part as loud as its
/// loudest packet, next to the loudest of all. The root makes quiet speech visible.
pub(super) fn waveform(loudness: &[f32]) -> Waveform {
    let loudest = loudness.iter().copied().fold(QUIET, f32::max);
    Waveform::new(std::array::from_fn(|part| {
        // With fewer packets than parts, neighbours share one.
        let start = part * loudness.len() / Waveform::PARTS;
        let end = ((part + 1) * loudness.len()).div_ceil(Waveform::PARTS);
        let here = loudness[start..end].iter().copied().fold(0.0, f32::max);
        ((here / loudest).sqrt() * f32::from(Waveform::LOUDEST)).round() as u8
    }))
}
