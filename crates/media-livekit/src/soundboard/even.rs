//! Making a sound as loud as every other: measured from the sound itself, so a file made
//! loud plays no louder.

use std::sync::Arc;
use std::time::Duration;

use yapp_ogg_opus::{RATE, Recording};
use yapp_protocol::soundboard::LONGEST;

use super::FADE_MS;
use crate::clips::Player;
use crate::noise::resample::Resampler;

/// How loud each ends up, in dBFS: 6 dB under everyone's voice (`crate::even`), measured
/// the same way.
const TARGET: f32 = -28.0;
/// The most any one block of it may be over [`TARGET`], in dB: a burst in a sound that's
/// quieter otherwise isn't let through as it is. One shorter than a block, or across two,
/// gets louder than this for that moment; [`HIGHEST`] is what holds it.
const BURST: f32 = 3.0;
/// The highest peak one may have, in dBFS. A sound that's mostly peak, such as a clap,
/// stays quieter instead.
const HIGHEST: f32 = -10.0;
/// More than this would only bring up the noise of a file with nothing in it, in dB.
const MOST_UP: f32 = 40.0;
/// How much of it is measured at a time: 50 ms.
const BLOCK: usize = RATE as usize / 20;
/// Blocks this far under the loudest, in dB, aren't what one hears it by: a pause, or its
/// dying away.
const COUNTS: f32 = 10.0;
/// 10 ms.
const PART: usize = RATE as usize / 100;

/// A sound ready to play, as loud as every other: mono.
#[derive(Clone)]
pub struct EvenSound {
    samples: Arc<[f32]>,
    rate: u32,
}

impl EvenSound {
    /// The sound in `file`, which may be anyone's bytes: refused if it isn't one, or is
    /// longer than one may be, whatever it says of itself.
    pub fn read(file: &[u8]) -> Result<EvenSound, String> {
        let recording = Recording::read(file, LONGEST).map_err(|e| e.to_string())?;
        let (mut player, mut decoded) = Player::new(recording, RATE, 1.0)?;
        let longest = (LONGEST.as_secs() * u64::from(RATE)) as usize;
        let mut samples = Vec::new();
        while !player.is_finished() && samples.len() < longest {
            player.decode_ahead();
            let from = samples.len();
            samples.resize(from + PART, 0.0);
            decoded.play(&mut samples[from..], 1);
        }
        even_out(&mut samples);
        fade_out(&mut samples);
        Ok(EvenSound {
            samples: samples.into(),
            rate: RATE,
        })
    }

    /// The same for speakers at `rate`. Refused if 48 kHz can't be turned into that rate.
    pub fn at_rate(&self, rate: u32) -> Result<EvenSound, String> {
        if rate == self.rate {
            return Ok(self.clone());
        }
        let mut resampler = Resampler::new(self.rate, rate)
            .ok_or_else(|| format!("the speakers run at {rate} Hz, which can't be used"))?;
        let mut samples = Vec::new();
        let mut part = vec![0.0; (rate / 100) as usize];
        // It's whole parts: see `read`.
        for from in self.samples.as_chunks::<PART>().0 {
            resampler.process(from, &mut part);
            samples.extend_from_slice(&part);
        }
        Ok(EvenSound {
            samples: samples.into(),
            rate,
        })
    }

    pub fn length(&self) -> Duration {
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(self.rate))
    }

    pub(super) fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub(super) fn rate(&self) -> u32 {
        self.rate
    }
}

/// How loud a sound is, as power (full scale is 1).
pub(super) struct Loudness {
    /// Where it's loud, taken together.
    pub(super) usual: f32,
    /// In its loudest block.
    pub(super) loudest: f32,
}

impl Loudness {
    pub(super) fn of(sound: &[f32]) -> Loudness {
        let power = |block: &[f32]| block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32;
        let blocks: Vec<f32> = sound.chunks(BLOCK).map(power).collect();
        let loudest = blocks.iter().copied().fold(0.0, f32::max);
        let counts = blocks
            .iter()
            .filter(|p| **p >= loudest * from_db(-COUNTS).powi(2));
        let (sum, count) = counts.fold((0.0, 0), |(sum, n), p| (sum + p, n + 1));
        let usual = if count == 0 { 0.0 } else { sum / count as f32 };
        Loudness { usual, loudest }
    }
}

fn even_out(sound: &mut [f32]) {
    let loud = Loudness::of(sound);
    let peak = sound.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    if loud.usual <= 0.0 {
        return;
    }
    let gain = (from_db(TARGET) / loud.usual.sqrt())
        .min(from_db(TARGET + BURST) / loud.loudest.sqrt())
        .min(from_db(HIGHEST) / peak)
        .min(from_db(MOST_UP));
    for sample in sound {
        *sample *= gain;
    }
}

/// A sound cut in the middle of something doesn't click.
fn fade_out(sound: &mut [f32]) {
    let length = (FADE_MS * RATE as f32 / 1_000.0) as usize;
    for (i, sample) in sound.iter_mut().rev().take(length).enumerate() {
        *sample *= i as f32 / length as f32;
    }
}

/// `db` as a factor on samples.
fn from_db(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}
