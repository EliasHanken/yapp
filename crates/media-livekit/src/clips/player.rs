//! Playing a recording: its packets decoded a little ahead of what the speakers need.
//!
//! Two sides, as in recording. The [`Player`] decodes on a thread of its owner's; the
//! [`Speakers`] hand the sound out on their audio thread. A lock-free queue sits between
//! them, so neither waits for the other.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use livekit::webrtc::native::opus::{MAX_PACKET_SAMPLES, OpusDecoder};
use yapp_ogg_opus::{RATE, Recording};

use super::PCM;
use super::tempo::Tempo;
use crate::noise::resample::Resampler;

/// 10 ms, which the resampler works in.
const PART: usize = RATE as usize / 100;
/// How far ahead of the speakers it decodes: a packet at its longest, and as much again
/// for a thread that comes late.
const AHEAD_MS: u32 = 240;
/// Decoded before the place it's to play from, and not heard: the decoder needs what came
/// before to sound right (RFC 7845, section 4.6, asks for 80 ms).
const RUN_UP: u64 = RATE as u64 * 80 / 1_000;
/// What's cut off fades out this fast, and what begins fades in: a cut would click.
const FADE_MS: f32 = 5.0;

/// The decoding side.
pub struct Player {
    recording: Recording,
    decoder: OpusDecoder,
    /// The packet to decode next.
    next: usize,
    /// Decoded samples still to drop: the encoder's delay, or a run-up.
    skip: u64,
    /// The recording's samples not decoded yet.
    left: u64,
    speed: f64,
    tempo: Tempo,
    /// At its speed, waiting to fill a whole [`PART`].
    ready: Vec<f32>,
    /// To the speakers' rate, when that's another.
    to_speakers: Option<Resampler>,
    part: Vec<f32>,
    queue: rtrb::Producer<f32>,
    /// How many samples went into the queue.
    queued: u64,
    /// Where in the recording the next part ends, in samples of it.
    at: f64,
    /// For each part in the queue: what `queued` was with it, and `at`.
    marks: VecDeque<(u64, f64)>,
    /// The mark the speakers last came by.
    reached: f64,
    heard: Arc<Heard>,
}

/// What the two sides tell each other, counted in the queue's samples.
#[derive(Default)]
struct Heard {
    /// Taken out of the queue so far.
    taken: AtomicU64,
    /// Those before this aren't to be heard any more: it plays from elsewhere now.
    dropped: AtomicU64,
}

/// The speakers' side.
pub struct Speakers {
    queue: rtrb::Consumer<f32>,
    heard: Arc<Heard>,
    /// How loud it is now, from 0 to 1, and how much that changes per sample in a fade.
    loud: f32,
    fade: f32,
    stopped: bool,
}

impl Player {
    /// Plays `recording` on speakers at `rate`, `speed` times as fast as it was spoken.
    /// Refused if 48 kHz can't be turned into that rate.
    pub fn new(recording: Recording, rate: u32, speed: f64) -> Result<(Player, Speakers), String> {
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
        let heard = Arc::new(Heard::default());
        let player = Player {
            skip: u64::from(recording.pre_skip()),
            left: recording.samples(),
            recording,
            decoder: OpusDecoder::new().map_err(|e| e.to_string())?,
            next: 0,
            speed,
            tempo: Tempo::new(speed),
            ready: Vec::new(),
            to_speakers,
            part: vec![0.0; part],
            queue,
            queued: 0,
            at: 0.0,
            marks: VecDeque::new(),
            reached: 0.0,
            heard: heard.clone(),
        };
        let speakers = Speakers {
            queue: waiting,
            heard,
            loud: 0.0,
            fade: 1_000.0 / (FADE_MS * rate as f32),
            stopped: false,
        };
        Ok((player, speakers))
    }

    /// Go on `to` this far into the recording. What was decoded ahead isn't heard.
    pub fn seek(&mut self, to: Duration) -> Result<(), String> {
        let to = to.as_micros() * u128::from(RATE) / 1_000_000;
        let to = u64::try_from(to).map_or(self.recording.samples(), |to| {
            to.min(self.recording.samples())
        });
        // Counted as the packets do, with the encoder's delay before the sound.
        let target = to + u64::from(self.recording.pre_skip());
        let (mut packet, mut start) = (0, 0);
        while let Some((_, samples)) = self.recording.packet(packet) {
            let end = start + samples as u64;
            if end > target.saturating_sub(RUN_UP) {
                break;
            }
            (packet, start) = (packet + 1, end);
        }
        self.decoder.reset().map_err(|e| e.to_string())?;
        self.next = packet;
        self.skip = target - start;
        self.left = self.recording.samples() - to;
        self.tempo = Tempo::new(self.speed);
        self.ready.clear();
        self.marks.clear();
        (self.at, self.reached) = (to as f64, to as f64);
        self.heard.dropped.store(self.queued, Ordering::Release);
        Ok(())
    }

    /// How many times as fast as it was spoken, from what's decoded next on.
    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed;
        self.tempo.set_speed(speed);
    }

    /// Decode as far ahead as there's room for. Call it every 50 ms or so.
    pub fn decode_ahead(&mut self) {
        // Only the room there is by now: the speakers make more as it goes on, and a slow
        // computer would never be done.
        for _ in 0..self.queue.slots() / self.part.len() {
            self.fill_ready();
            if self.ready.is_empty() {
                return;
            }
            // The last part ends in silence.
            let whole = self.ready.len().max(PART);
            self.ready.resize(whole, 0.0);
            match &mut self.to_speakers {
                Some(resampler) => resampler.process(&self.ready[..PART], &mut self.part),
                None => self.part.copy_from_slice(&self.ready[..PART]),
            }
            self.ready.drain(..PART);
            for sample in &self.part {
                // There's room: checked above.
                let _ = self.queue.push(*sample);
            }
            self.queued += self.part.len() as u64;
            self.at += PART as f64 * self.speed;
            self.marks.push_back((self.queued, self.at));
        }
    }

    /// A whole [`PART`] in `ready` (a step of the tempo is more than that), or what's left.
    fn fill_ready(&mut self) {
        while self.ready.len() < PART && !self.tempo.step(&mut self.ready) {
            match (self.left, self.tempo.has_ended()) {
                (0, true) => return,
                (0, false) => self.tempo.end(),
                _ => self.decode_packet(),
            }
        }
    }

    /// One packet more. One that can't be decoded plays as silence of the length it says,
    /// so what follows stays where it was.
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
        let skipped = self.skip.min(samples as u64) as usize;
        self.skip -= skipped as u64;
        let heard = &pcm[skipped..samples];
        let heard = &heard[..heard
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX))];
        self.left -= heard.len() as u64;
        let heard: Vec<f32> = heard.iter().map(|s| f32::from(*s) / PCM).collect();
        self.tempo.push(&heard);
    }

    /// How far into the recording the speakers are.
    pub fn position(&mut self) -> Duration {
        let taken = self.heard.taken.load(Ordering::Relaxed);
        while let Some((_, at)) = self.marks.pop_front_if(|(queued, _)| *queued <= taken) {
            self.reached = at;
        }
        let position = Duration::from_secs_f64(self.reached / f64::from(RATE));
        position.min(self.recording.length())
    }

    /// Everything has been played.
    pub fn is_finished(&self) -> bool {
        self.left == 0
            && self.tempo.has_ended()
            && self.ready.is_empty()
            && self.heard.taken.load(Ordering::Relaxed) >= self.queued
    }
}

impl Speakers {
    /// Fades what plays out, and plays nothing after it. Real-time safe.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    /// Fills `out` (interleaved frames of `channels`), the same on every channel, with
    /// silence where nothing is ready. Real-time safe.
    pub fn play(&mut self, out: &mut [f32], channels: usize) {
        let mut taken = self.heard.taken.load(Ordering::Relaxed);
        let dropped = self.heard.dropped.load(Ordering::Acquire);
        for frame in out.chunks_mut(channels.max(1)) {
            frame.fill(self.next(&mut taken, dropped));
        }
        self.heard.taken.store(taken, Ordering::Relaxed);
    }

    /// The next sample, `taken` having been taken before it.
    fn next(&mut self, taken: &mut u64, dropped: u64) -> f32 {
        let leaves = self.stopped || *taken < dropped;
        if leaves && self.loud <= 0.0 {
            if self.stopped {
                return 0.0;
            }
            // At most what the queue holds, and nothing is waited for.
            while *taken < dropped && self.queue.pop().is_ok() {
                *taken += 1;
            }
        }
        let Ok(sample) = self.queue.pop() else {
            return 0.0;
        };
        *taken += 1;
        let change = if *taken <= dropped || self.stopped {
            -self.fade
        } else {
            self.fade
        };
        self.loud = (self.loud + change).clamp(0.0, 1.0);
        sample * self.loud
    }
}
