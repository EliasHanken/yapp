//! Turns the volume of a frame, holding back the peaks a boost would clip.

use super::limiter::{Limiter, STEPS, ceiling};

/// One volume control: what it holds back carries over from frame to frame.
#[derive(Debug, Default)]
pub(crate) struct Turn {
    limiter: Limiter,
}

impl Turn {
    /// Nothing is held back: a gain of 1 would leave a frame as it is.
    pub(super) fn is_idle(&self) -> bool {
        self.limiter.is_idle()
    }

    /// Turns the frame's volume evenly from one gain to the other, holding back peaks.
    pub(crate) fn turn(&mut self, from: f32, to: f32, channels: usize, samples: &mut [i16]) {
        let per_channel = samples.len() / channels;
        let edge = |step: usize| step * per_channel / STEPS;
        let volume = |step: usize| from + (to - from) * step as f32 / STEPS as f32;
        let (mut peaks, mut boosts) = ([0.0; STEPS], [0.0; STEPS]);
        for step in 0..STEPS {
            let part = &samples[edge(step) * channels..edge(step + 1) * channels];
            let peak = part.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            peaks[step] = f32::from(peak) / 32_768.0;
            boosts[step] = volume(step).max(volume(step + 1));
        }
        let held = self.limiter.follow(&peaks, &boosts);
        for step in 0..STEPS {
            let part = &mut samples[edge(step) * channels..edge(step + 1) * channels];
            let (first, last) = (volume(step) * held[step], volume(step + 1) * held[step + 1]);
            let slope = (last - first) / (part.len() / channels) as f32;
            let most = ceiling(peaks[step]) * 32_768.0;
            for (i, frame) in part.chunks_exact_mut(channels).enumerate() {
                let gain = first + slope * i as f32;
                for sample in frame {
                    // In range, but for full scale itself, which the cast saturates.
                    *sample = (f32::from(*sample) * gain).clamp(-most, most).round() as i16;
                }
            }
        }
    }
}
