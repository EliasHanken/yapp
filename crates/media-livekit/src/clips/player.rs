//! Playing a recording: its packets decoded a little ahead of what the speakers need.
//!
//! Two sides, as in recording. The [`Player`] decodes on a thread of its owner's; the
//! [`Speakers`] hand the sound out on their audio thread. A lock-free queue sits between
//! them, so neither waits for the other.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use livekit::webrtc::native::opus::{MAX_PACKET_SAMPLES, OpusDecoder};
use yapp_ogg_opus::{RATE, Recording};
use yapp_protocol::voice_messages::LONGEST;

use super::PCM;
use crate::noise::resample::Resampler;

/// 10 ms, which the resampler works in.
const PART: usize = RATE as usize / 100;
/// How far ahead of the speakers it decodes: a packet at its longest, and as much again
/// for a thread that comes late.
const AHEAD_MS: u32 = 240;

/// The decoding side.
pub struct Player {
    recording: Recording,
    decoder: OpusDecoder,
    /// The packet to decode next.
    next: usize,
    /// Decoded samples still to drop: the encoder's delay.
    skip: usize,
    /// The recording's samples not decoded yet.
    left: u64,
    /// Decoded, waiting to fill a whole [`PART`].
    decoded: Vec<f32>,
    /// To the speakers' rate, when that's another.
    to_speakers: Option<Resampler>,
    part: Vec<f32>,
    queue: rtrb::Producer<f32>,
    /// What was handed to the speakers' side and what it played, in its samples.
    queued: u64,
    played: Arc<AtomicU64>,
    rate: u32,
}

/// The speakers' side.
pub struct Speakers {
    queue: rtrb::Consumer<f32>,
    played: Arc<AtomicU64>,
}

impl Player {
    /// Plays the voice message in `file`, which may be anyone's bytes, on speakers at
    /// `rate`. Refused if it isn't one, or if 48 kHz can't be turned into that rate.
    pub fn new(file: &[u8], rate: u32) -> Result<(Player, Speakers), String> {
        let recording = Recording::read(file, LONGEST).map_err(|e| e.to_string())?;
        let to_speakers = match rate == RATE {
            true => None,
            false => Some(
                Resampler::new(RATE, rate)
                    .ok_or_else(|| format!("the speakers run at {rate} Hz, which can't be used"))?,
            ),
        };
        let part = (rate / 100) as usize;
        let ahead = (u64::from(rate) * u64::from(AHEAD_MS) / 1_000) as usize;
        let (queue, waiting) = rtrb::RingBuffer::new(ahead);
        let played = Arc::new(AtomicU64::new(0));
        let player = Player {
            skip: usize::from(recording.pre_skip()),
            left: recording.samples(),
            recording,
            decoder: OpusDecoder::new().map_err(|e| e.to_string())?,
            next: 0,
            decoded: Vec::new(),
            to_speakers,
            part: vec![0.0; part],
            queue,
            queued: 0,
            played: played.clone(),
            rate,
        };
        let speakers = Speakers {
            queue: waiting,
            played,
        };
        Ok((player, speakers))
    }

    /// Decode as far ahead as there's room for. Call it every 50 ms or so.
    pub fn decode_ahead(&mut self) {
        while self.queue.slots() >= self.part.len() {
            while self.decoded.len() < PART && self.left > 0 {
                self.decode_packet();
            }
            if self.decoded.is_empty() {
                return;
            }
            // The last part ends in silence.
            let whole = self.decoded.len().max(PART);
            self.decoded.resize(whole, 0.0);
            match &mut self.to_speakers {
                Some(resampler) => resampler.process(&self.decoded[..PART], &mut self.part),
                None => self.part.copy_from_slice(&self.decoded[..PART]),
            }
            self.decoded.drain(..PART);
            for sample in &self.part {
                // There's room: checked above.
                let _ = self.queue.push(*sample);
            }
            self.queued += self.part.len() as u64;
        }
    }

    /// One packet more into `decoded`. One that can't be decoded plays as silence of the
    /// length it says, so what follows stays where it was.
    fn decode_packet(&mut self) {
        let Some((packet, samples)) = self.recording.packet(self.next) else {
            // The packets add up to at least the length: the reader checked.
            self.left = 0;
            return;
        };
        self.next += 1;
        let mut pcm = [0; MAX_PACKET_SAMPLES];
        if let Err(e) = self.decoder.decode(packet, &mut pcm) {
            tracing::debug!(error = %e, "a packet of a voice message plays as silence");
            pcm.fill(0);
        }
        let skipped = self.skip.min(samples);
        self.skip -= skipped;
        let heard = &pcm[skipped..samples];
        let heard = &heard[..heard
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX))];
        self.left -= heard.len() as u64;
        self.decoded
            .extend(heard.iter().map(|s| f32::from(*s) / PCM));
    }

    /// How far the speakers are.
    pub fn position(&self) -> Duration {
        let played = self.played.load(Ordering::Relaxed);
        let position = Duration::from_micros(played * 1_000_000 / u64::from(self.rate));
        position.min(self.recording.length())
    }

    /// Everything has been played.
    pub fn is_finished(&self) -> bool {
        self.left == 0
            && self.decoded.is_empty()
            && self.played.load(Ordering::Relaxed) >= self.queued
    }
}

impl Speakers {
    /// Fills `out` (interleaved frames of `channels`), the same on every channel, with
    /// silence where nothing is ready. Real-time safe.
    pub fn play(&mut self, out: &mut [f32], channels: usize) {
        let mut played = 0;
        for frame in out.chunks_mut(channels.max(1)) {
            let sample = self.queue.pop();
            played += u64::from(sample.is_ok());
            frame.fill(sample.unwrap_or(0.0));
        }
        self.played.fetch_add(played, Ordering::Relaxed);
    }
}
