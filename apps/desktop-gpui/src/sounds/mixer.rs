//! Mixing sounds into an output buffer: one-shots, rings that repeat on their schedule,
//! and a short fade when a ring stops so it never clicks. Pure arithmetic, so it is
//! tested without audio hardware; the output thread only calls [`Mixer::fill`].

use std::time::Duration;

use super::ring::Ring;
use super::wav::{self, Pcm};

/// A stopped ring fades out over this long instead of cutting off mid-note.
const STOP_FADE: Duration = Duration::from_millis(20);

/// The sounds playing now, at the output's sample rate.
#[derive(Debug)]
pub struct Mixer {
    rate: u32,
    voices: Vec<Voice>,
}

#[derive(Debug)]
struct Voice {
    pcm: Pcm<'static>,
    gain: f32,
    /// Where in the sound we are, in its own samples (fractional when resampling).
    at: f64,
    /// This pass's gain on top of `gain` (a ring's schedule; 1 for a one-shot).
    pass_gain: f32,
    ring: Option<Looping>,
    /// Frames left of a fade-out, and its length.
    fading: Option<(u32, u32)>,
}

/// Where a ring is in its schedule.
#[derive(Debug)]
struct Looping {
    ring: Ring,
    /// Which pass this is, from 0.
    index: u32,
    /// Output frames since the ring started.
    clock: u64,
    /// When the next pass starts, in output frames.
    next: u64,
}

impl Mixer {
    pub fn new(rate: u32) -> Self {
        Mixer {
            rate: rate.max(1),
            voices: Vec::new(),
        }
    }

    /// Start afresh at a new output rate (a new output stream), dropping what played.
    pub fn reset(&mut self, rate: u32) {
        *self = Mixer::new(rate);
    }

    pub fn play(&mut self, pcm: Pcm<'static>, gain: f32) {
        self.voices.push(Voice {
            pcm,
            gain,
            at: 0.0,
            pass_gain: 1.0,
            ring: None,
            fading: None,
        });
    }

    /// Start `ring`, or start it over if it's already going.
    pub fn ring(&mut self, ring: Ring, pcm: Pcm<'static>, gain: f32) {
        // One still fading out finishes its fade: cutting it would click.
        self.voices
            .retain(|v| !v.is_ring(ring) || v.fading.is_some());
        let first = ring.nth_loop(0, Duration::ZERO);
        self.voices.push(Voice {
            pcm,
            gain,
            at: 0.0,
            pass_gain: first.gain,
            ring: Some(Looping {
                ring,
                index: 0,
                clock: 0,
                next: frames(first.period, self.rate),
            }),
            fading: None,
        });
    }

    /// Stop `ring`, fading it out over [`STOP_FADE`].
    pub fn stop(&mut self, ring: Ring) {
        let fade = frames(STOP_FADE, self.rate).max(1) as u32;
        for v in self.voices.iter_mut().filter(|v| v.is_ring(ring)) {
            v.fading.get_or_insert((fade, fade));
        }
    }

    /// Nothing is playing.
    pub fn is_idle(&self) -> bool {
        self.voices.is_empty()
    }

    /// Mix into `out`, interleaved with `channels` channels; every channel gets the
    /// same (mono) signal.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        let step = f64::from(wav::RATE) / f64::from(self.rate);
        for frame in out.chunks_mut(channels.max(1)) {
            let mut sum = 0.0;
            for v in &mut self.voices {
                sum += v.next(step, self.rate);
            }
            frame.fill(sum.clamp(-1.0, 1.0));
        }
        self.voices.retain(|v| !v.is_done());
    }
}

impl Voice {
    fn is_ring(&self, ring: Ring) -> bool {
        self.ring.as_ref().is_some_and(|l| l.ring == ring)
    }

    /// The next output sample; `step` is the sound's samples per output frame.
    fn next(&mut self, step: f64, rate: u32) -> f32 {
        if let Some(l) = &mut self.ring {
            if l.clock == l.next {
                l.index += 1;
                let elapsed = Duration::from_secs_f64(l.clock as f64 / f64::from(rate));
                let pass = l.ring.nth_loop(l.index, elapsed);
                l.next = l.clock + frames(pass.period, rate).max(1);
                self.pass_gain = pass.gain;
                self.at = 0.0;
            }
            l.clock += 1;
        }
        let mut s = interpolate(self.pcm, self.at) * self.gain * self.pass_gain;
        self.at += step;
        if let Some((left, total)) = &mut self.fading {
            s *= *left as f32 / *total as f32;
            *left = left.saturating_sub(1);
        }
        s
    }

    fn is_done(&self) -> bool {
        match (self.fading, &self.ring) {
            (Some((0, _)), _) => true,
            (_, Some(_)) => false,
            (_, None) => self.at >= self.pcm.len() as f64,
        }
    }
}

fn frames(d: Duration, rate: u32) -> u64 {
    (d.as_secs_f64() * f64::from(rate)).round() as u64
}

/// The sound at fractional position `at`, interpolated linearly; silence past the end.
fn interpolate(pcm: Pcm<'_>, at: f64) -> f32 {
    let i = at as usize;
    if i >= pcm.len() {
        return 0.0;
    }
    let frac = (at - i as f64) as f32;
    let a = pcm.sample(i);
    let b = if i + 1 < pcm.len() {
        pcm.sample(i + 1)
    } else {
        0.0
    };
    a + (b - a) * frac
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sound of `n` samples at a constant `level`, as a WAV file that lives forever.
    fn constant(n: usize, level: i16) -> Pcm<'static> {
        let mut bytes =
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data"
                .to_vec();
        bytes.extend((2 * n as u32).to_le_bytes());
        for _ in 0..n {
            bytes.extend(level.to_le_bytes());
        }
        wav::read(Box::leak(bytes.into_boxed_slice())).unwrap()
    }

    fn run(mixer: &mut Mixer, frames: usize, channels: usize) -> Vec<f32> {
        let mut out = vec![9.0; frames * channels];
        mixer.fill(&mut out, channels);
        out
    }

    #[test]
    fn a_sound_plays_once_at_its_gain_then_the_mixer_is_idle() {
        let mut m = Mixer::new(wav::RATE);
        m.play(constant(100, 16384), 0.5);
        let out = run(&mut m, 150, 1);
        assert!(
            out[..99].iter().all(|s| (s - 0.25).abs() < 1e-6),
            "{:?}",
            &out[..4]
        );
        assert!(
            out[100..].iter().all(|s| *s == 0.0),
            "silence after, and every sample written"
        );
        assert!(m.is_idle());
    }

    #[test]
    fn every_channel_gets_the_same_signal_and_loud_mixes_are_clipped() {
        let mut m = Mixer::new(wav::RATE);
        m.play(constant(10, 30000), 1.0);
        m.play(constant(10, 30000), 1.0);
        let out = run(&mut m, 4, 2);
        assert_eq!(out, vec![1.0; 8]);
    }

    #[test]
    fn a_sound_lasts_as_long_at_44_1_khz_as_at_48() {
        let mut m = Mixer::new(44_100);
        m.play(constant(4800, 16384), 1.0); // 100 ms
        let out = run(&mut m, 4410 + 10, 1);
        let heard = out.iter().filter(|s| **s > 0.0).count();
        assert!((4409..=4411).contains(&heard), "{heard} frames");
    }

    #[test]
    fn a_ring_repeats_on_its_schedule_until_stopped_then_fades_without_a_jump() {
        let rate = 1000; // small numbers: one frame a millisecond
        let mut m = Mixer::new(rate);
        let pcm = constant(4800, 16384); // 100 ms at 48 kHz
        m.ring(Ring::Incoming, pcm, 1.0);
        let period = frames(Ring::Incoming.nth_loop(0, Duration::ZERO).period, rate) as usize;
        let out = run(&mut m, 2 * period + 50, 1);
        let starts: Vec<usize> = (0..out.len())
            .filter(|&i| out[i] > 0.0 && (i == 0 || out[i - 1] == 0.0))
            .collect();
        assert_eq!(starts, vec![0, period, 2 * period]);
        assert!(
            out[period] > out[0],
            "the second pass is louder: the ring fades in"
        );

        m.stop(Ring::Incoming);
        let out = run(&mut m, 30, 1);
        let jumps = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(jumps < 0.1, "fades, doesn't cut: biggest step {jumps}");
        assert!(m.is_idle(), "gone once faded");
    }

    #[test]
    fn starting_a_ring_again_restarts_it_instead_of_doubling_it() {
        let mut m = Mixer::new(wav::RATE);
        m.ring(Ring::Outgoing, constant(10, 1000), 1.0);
        m.ring(Ring::Outgoing, constant(10, 1000), 1.0);
        let one = run(&mut m, 1, 1)[0];
        let mut single = Mixer::new(wav::RATE);
        single.ring(Ring::Outgoing, constant(10, 1000), 1.0);
        assert_eq!(one, run(&mut single, 1, 1)[0]);
    }

    #[test]
    fn a_ring_started_again_while_fading_out_lets_the_fade_finish() {
        let mut m = Mixer::new(wav::RATE);
        m.ring(Ring::Incoming, constant(48_000, 16384), 1.0);
        let before = *run(&mut m, 2000, 1).last().unwrap();
        m.stop(Ring::Incoming);
        // Silent, so all that's heard is the old one fading.
        m.ring(Ring::Incoming, constant(48_000, 16384), 0.0);
        let after = run(&mut m, 1, 1)[0];
        assert!(
            (after - before).abs() < 0.05,
            "no jump: {before} then {after}"
        );
    }

    #[test]
    fn stopping_one_ring_leaves_other_sounds_playing() {
        let mut m = Mixer::new(wav::RATE);
        m.ring(Ring::Incoming, constant(10, 1000), 1.0);
        m.play(constant(48_000, 1000), 1.0);
        m.stop(Ring::Incoming);
        run(&mut m, 2000, 1);
        assert!(!m.is_idle());
    }
}
