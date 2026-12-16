//! "Check my mic": a few seconds of the microphone, kept in memory and played back.
//! Mono at the microphone's rate while recording, then played at the speakers' rate.

use std::time::Duration;

/// Recording from the microphone, until it has `length` of sound.
#[derive(Debug)]
pub struct Recording {
    rate: u32,
    samples: Vec<f32>,
    want: usize,
}

impl Recording {
    pub fn new(rate: u32, length: Duration) -> Self {
        // A few seconds at most: the cast can't truncate.
        let want = (f64::from(rate) * length.as_secs_f64()).round() as usize;
        Recording {
            rate,
            samples: Vec::with_capacity(want),
            want,
        }
    }

    /// Adds `interleaved` frames of `channels`, mixed down to one; what comes after
    /// it's full is left out.
    pub fn push(&mut self, interleaved: &[f32], channels: usize) {
        let channels = channels.max(1);
        let room = self.want - self.samples.len();
        let frames = interleaved.chunks_exact(channels).take(room);
        self.samples
            .extend(frames.map(|frame| frame.iter().sum::<f32>() / channels as f32));
    }

    /// How much is recorded, from 0 to 1.
    pub fn progress(&self) -> f32 {
        share(self.samples.len() as f64, self.want as f64)
    }

    pub fn is_full(&self) -> bool {
        self.samples.len() >= self.want
    }

    pub fn into_clip(self) -> Clip {
        Clip {
            rate: self.rate,
            samples: self.samples,
        }
    }
}

/// A recorded sound: mono samples at `rate`.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub rate: u32,
    pub samples: Vec<f32>,
}

/// Plays a clip to speakers running at `rate`.
#[derive(Debug)]
pub struct Player {
    clip: Clip,
    /// Clip samples per speaker frame.
    step: f64,
    /// Where in the clip, in its samples.
    at: f64,
}

impl Player {
    pub fn new(clip: Clip, rate: u32) -> Self {
        let step = f64::from(clip.rate) / f64::from(rate.max(1));
        Player {
            clip,
            step,
            at: 0.0,
        }
    }

    /// Fills `out`, interleaved frames of `channels`, with the clip on every channel,
    /// and silence once it's over.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        for frame in out.chunks_mut(channels.max(1)) {
            let sample = self.sample();
            frame.fill(sample);
            if !self.is_done() {
                self.at += self.step;
            }
        }
    }

    /// How much has played, from 0 to 1.
    pub fn progress(&self) -> f32 {
        share(self.at, self.clip.samples.len() as f64)
    }

    pub fn is_done(&self) -> bool {
        self.at >= self.clip.samples.len() as f64
    }

    /// The clip at `at`, between its samples by a straight line.
    fn sample(&self) -> f32 {
        let samples = &self.clip.samples;
        // Non-negative and within the clip while it plays.
        let i = self.at.floor() as usize;
        let Some(&here) = samples.get(i) else {
            return 0.0;
        };
        let next = samples.get(i + 1).copied().unwrap_or(here);
        let t = (self.at - self.at.floor()) as f32;
        here + (next - here) * t
    }
}

/// `part` of `whole`, from 0 to 1 (all of nothing is done).
fn share(part: f64, whole: f64) -> f32 {
    if whole <= 0.0 {
        return 1.0;
    }
    (part / whole).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_mixes_down_to_one_channel_and_stops_when_full() {
        let mut rec = Recording::new(4, Duration::from_secs(1));
        rec.push(&[0.2, 0.4, -0.2, -0.4], 2);
        assert_eq!(rec.progress(), 0.5);
        assert!(!rec.is_full());
        rec.push(&[1.0, 1.0, 0.5, 0.5, 0.9, 0.9], 2);
        assert!(rec.is_full());
        assert_eq!(rec.progress(), 1.0);
        let clip = rec.into_clip();
        assert_eq!(clip.rate, 4);
        let rounded: Vec<f32> = clip
            .samples
            .iter()
            .map(|s| (s * 100.0).round() / 100.0)
            .collect();
        assert_eq!(rounded, [0.3, -0.3, 1.0, 0.5], "the rest is left out");
    }

    #[test]
    fn a_clip_plays_on_every_channel_then_silence() {
        let clip = Clip {
            rate: 48_000,
            samples: vec![0.1, 0.2, 0.3],
        };
        let mut player = Player::new(clip, 48_000);
        let mut out = [9.0; 8];
        player.fill(&mut out, 2);
        assert_eq!(out, [0.1, 0.1, 0.2, 0.2, 0.3, 0.3, 0.0, 0.0]);
        assert!(player.is_done());
        assert_eq!(player.progress(), 1.0);
    }

    #[test]
    fn a_clip_plays_at_its_own_speed_on_speakers_at_another_rate() {
        let clip = Clip {
            rate: 48_000,
            samples: vec![0.0, 0.2, 0.4, 0.6],
        };
        let mut player = Player::new(clip, 24_000);
        let mut out = [0.0; 1];
        player.fill(&mut out, 1);
        assert_eq!(player.progress(), 0.5, "two clip samples a frame");
        assert!(!player.is_done());

        let clip = Clip {
            rate: 24_000,
            samples: vec![0.0, 0.4],
        };
        let mut player = Player::new(clip, 48_000);
        let mut out = [0.0; 3];
        player.fill(&mut out, 1);
        assert!(
            (out[1] - 0.2).abs() < 1e-6,
            "in between, interpolated: {out:?}"
        );
    }

    #[test]
    fn an_empty_clip_is_done_at_once() {
        let player = Player::new(
            Clip {
                rate: 48_000,
                samples: Vec::new(),
            },
            48_000,
        );
        assert!(player.is_done());
        assert_eq!(player.progress(), 1.0);
    }
}
