//! Fixed-ratio resampling, 10 ms at a time: between a capture rate below 48 kHz (8, 16
//! or 32 kHz: a Bluetooth headset in call mode, or a 32 kHz USB microphone) and the
//! 48 kHz the suppressors work at, and between 44.1 and 48 kHz (headphones that only
//! play at 44.1 kHz, as many Bluetooth ones do while listening).
//!
//! A polyphase windowed-sinc filter: up by `up`, low-pass, down by `down`. With 10 ms
//! frames the ratio divides evenly (16 kHz: 160 in, 480 out), so every frame starts on
//! the same phase and state is only the input's last few samples. Allocates once, in
//! [`Resampler::new`]; [`Resampler::process`] doesn't.

use std::f64::consts::PI;

/// Filter taps per input sample at the lower rate's side: 24 keeps aliasing under about
/// -60 dB and adds under 1.5 ms.
const TAPS: usize = 24;

/// The largest either side of the reduced ratio may be: 44.1 and 48 kHz reduce to
/// 147/160. The filter then holds about 4,000 coefficients, made once.
const MAX_RATIO_TERM: usize = 160;

#[derive(Debug)]
pub(crate) struct Resampler {
    up: usize,
    down: usize,
    /// Coefficients per phase.
    taps: usize,
    /// `up` phases of `taps` coefficients, phase-major.
    coefficients: Vec<f32>,
    /// The last `taps - 1` input samples, then this frame's.
    history: Vec<f32>,
    frame_in: usize,
}

impl Resampler {
    /// From `from` to `to` Hz, both multiples of 100 whose ratio reduces to numbers up to
    /// [`MAX_RATIO_TERM`] (as 8, 16, 32, 44.1 and 48 kHz do). `None` for any other pair.
    pub(crate) fn new(from: u32, to: u32) -> Option<Resampler> {
        if from == 0 || to == 0 || !from.is_multiple_of(100) || !to.is_multiple_of(100) {
            return None;
        }
        let g = gcd(from, to);
        let (up, down) = ((to / g) as usize, (from / g) as usize);
        if up > MAX_RATIO_TERM || down > MAX_RATIO_TERM {
            return None;
        }
        // Low-pass at the lower of the two Nyquist rates, at the upsampled rate, with a
        // little room for the transition band.
        let cutoff = 0.5 / up.max(down) as f64 * 0.92;
        let taps = TAPS * up.max(down) / up;
        let length = up * taps;
        let centre = (length - 1) as f64 / 2.0;
        let mut prototype = Vec::with_capacity(length);
        for n in 0..length {
            let x = n as f64 - centre;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            // Blackman window.
            let w = 0.42 - 0.5 * (2.0 * PI * n as f64 / (length - 1) as f64).cos()
                + 0.08 * (4.0 * PI * n as f64 / (length - 1) as f64).cos();
            // Upsampling by inserting zeros divides the level by `up`: gain it back.
            prototype.push(sinc * w * up as f64);
        }
        let mut coefficients = vec![0.0; length];
        for phase in 0..up {
            for tap in 0..taps {
                coefficients[phase * taps + tap] = prototype[phase + tap * up] as f32;
            }
        }
        let frame_in = (from / 100) as usize;
        Some(Resampler {
            up,
            down,
            taps,
            coefficients,
            history: vec![0.0; taps - 1 + frame_in],
            frame_in,
        })
    }

    /// Samples in one 10 ms frame of input.
    #[cfg(test)]
    pub(crate) fn frame_in(&self) -> usize {
        self.frame_in
    }

    /// Forgets the input before.
    pub(crate) fn reset(&mut self) {
        self.history.fill(0.0);
    }

    /// Resamples one 10 ms frame: `input` is [`Self::frame_in`] long, `output` 10 ms at
    /// the other rate.
    pub(crate) fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let start = self.taps - 1;
        self.history[start..].copy_from_slice(input);
        for (k, out) in output.iter_mut().enumerate() {
            let t = k * self.down;
            let (n, phase) = (t / self.up, t % self.up);
            let taps = &self.coefficients[phase * self.taps..(phase + 1) * self.taps];
            // Newest input first: tap j weighs the sample j behind `n`.
            let newest = start + n;
            let mut acc = 0.0;
            for (j, c) in taps.iter().enumerate() {
                acc += c * self.history[newest - j];
            }
            *out = acc;
        }
        self.history.copy_within(self.frame_in.., 0);
    }
}

pub(crate) fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, rate: u32, frames: usize) -> Vec<f32> {
        (0..frames * rate as usize / 100)
            .map(|i| (2.0 * PI * hz * i as f64 / f64::from(rate)).sin() as f32 * 8_000.0)
            .collect()
    }

    fn run(r: &mut Resampler, input: &[f32], out_per_frame: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut frame = vec![0.0; out_per_frame];
        for chunk in input.chunks(r.frame_in()) {
            r.process(chunk, &mut frame);
            out.extend_from_slice(&frame);
        }
        out
    }

    /// How much of `x` is a sine at `hz` (any phase) against everything else, in dB.
    fn tone_to_rest(x: &[f32], hz: f64, rate: u32) -> f64 {
        let w = 2.0 * PI * hz / f64::from(rate);
        let (mut ss, mut sc, mut cc, mut xs, mut xc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (n, v) in x.iter().enumerate() {
            let (s, c, v) = ((w * n as f64).sin(), (w * n as f64).cos(), f64::from(*v));
            ss += s * s;
            sc += s * c;
            cc += c * c;
            xs += v * s;
            xc += v * c;
        }
        // Least squares: x ≈ a sin + b cos.
        let det = ss * cc - sc * sc;
        let (a, b) = ((xs * cc - xc * sc) / det, (xc * ss - xs * sc) / det);
        let (mut fit, mut rest) = (0.0, 0.0);
        for (n, v) in x.iter().enumerate() {
            let t = a * (w * n as f64).sin() + b * (w * n as f64).cos();
            fit += t * t;
            rest += (f64::from(*v) - t).powi(2);
        }
        10.0 * (fit / rest).log10()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn the_usual_device_rates_are_taken_and_odd_ones_refused() {
        assert!(Resampler::new(16_000, 48_000).is_some());
        assert!(Resampler::new(8_000, 48_000).is_some());
        assert!(Resampler::new(32_000, 48_000).is_some());
        assert!(Resampler::new(44_100, 48_000).is_some(), "147/160");
        assert!(Resampler::new(48_000, 44_100).is_some());
        assert!(Resampler::new(47_900, 48_000).is_none(), "479/480");
        assert!(Resampler::new(0, 48_000).is_none());
    }

    #[test]
    fn between_44_1_and_48_khz_the_tone_comes_back_clean() {
        let mut up = Resampler::new(44_100, 48_000).unwrap();
        let mut down = Resampler::new(48_000, 44_100).unwrap();
        let tone = sine(1_000.0, 44_100, 50);
        let high = run(&mut up, &tone, 480);
        assert_eq!(high.len(), 50 * 480);
        let settled = &high[4_800..];
        assert!(
            (rms(settled) / rms(&tone) - 1.0).abs() < 0.02,
            "the level is kept going up"
        );
        let snr = tone_to_rest(settled, 1_000.0, 48_000);
        assert!(snr > 50.0, "up: {snr:.1} dB");
        let back = run(&mut down, &high, 441);
        let settled = &back[4_410..];
        assert!(
            (rms(settled) / rms(&tone) - 1.0).abs() < 0.02,
            "the level is kept going down"
        );
        let snr = tone_to_rest(settled, 1_000.0, 44_100);
        assert!(snr > 50.0, "down: {snr:.1} dB");
    }

    #[test]
    fn up_and_back_down_gives_the_tone_back() {
        for rate in [8_000, 16_000, 32_000] {
            let mut up = Resampler::new(rate, 48_000).unwrap();
            let mut down = Resampler::new(48_000, rate).unwrap();
            let tone = sine(440.0, rate, 50);
            let high = run(&mut up, &tone, 480);
            assert_eq!(high.len(), 50 * 480);
            assert!(
                (rms(&high[4_800..]) / rms(&tone) - 1.0).abs() < 0.02,
                "{rate}: the level is kept going up"
            );
            let back = run(&mut down, &high, rate as usize / 100);
            // Past the filters' start: a clean 440 Hz tone at the input's level.
            let settled = &back[rate as usize / 10..];
            assert!(
                (rms(settled) / rms(&tone) - 1.0).abs() < 0.02,
                "{rate}: the level is kept going down"
            );
            let snr = tone_to_rest(settled, 440.0, rate);
            assert!(snr > 50.0, "{rate}: {snr:.1} dB");
        }
    }

    #[test]
    fn what_cant_be_carried_at_the_lower_rate_is_filtered_out() {
        let mut down = Resampler::new(48_000, 16_000).unwrap();
        // 12 kHz would fold back to 4 kHz at 16 kHz.
        let high = sine(12_000.0, 48_000, 20);
        let out = run(&mut down, &high, 160);
        let ratio = rms(&out[800..]) / rms(&high);
        assert!(
            20.0 * ratio.log10() < -50.0,
            "{:.1} dB",
            20.0 * ratio.log10()
        );
    }
}
