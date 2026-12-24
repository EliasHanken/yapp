//! The last thing your microphone's sound goes through on this device: shut while you're
//! muted, so what's handed on to be sent is silence from that moment, whatever happens to
//! the mute itself on its way.
//!
//! Muting the track doesn't do that alone. The 10 ms after it still go out nearly whole,
//! and the media server drops them only if it has heard of the mute by then.
//!
//! Shut, noise suppression hears silence too: it holds some of what it's given back for
//! up to 30 ms, and that would come out on opening.

use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::native::capture_processing::CaptureProcessor;

use crate::noise::CaptureNoise;

/// Opens and shuts it. Cheap to clone: all clones are the same gate.
#[derive(Debug, Clone, Default)]
pub(crate) struct Gate(Arc<AtomicBool>);

impl Gate {
    /// Whether sound passes from now on. One that isn't told yet is shut.
    pub(crate) fn set_open(&self, open: bool) {
        self.0.store(open, Ordering::SeqCst);
    }

    pub(crate) fn is_open(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Noise suppression, and the gate behind it. Real-time safe, as that is.
pub(crate) struct Gated {
    noise: CaptureNoise,
    gate: Gate,
    /// The last sample that passed: where silence starts from.
    last: f32,
    /// This piece is silence, from here down. For the channels after the first.
    silent_from: Option<f32>,
}

impl Gated {
    pub(crate) fn new(noise: CaptureNoise, gate: Gate) -> Self {
        Gated {
            noise,
            gate,
            last: 0.0,
            silent_from: None,
        }
    }

    /// For sound that isn't your microphone's: it passes as it comes.
    #[cfg(test)]
    pub(crate) fn passing() -> Self {
        let (unchanged, _) = CaptureNoise::new(None);
        let gate = Gate::default();
        gate.set_open(true);
        Gated::new(unchanged, gate)
    }

    /// One 10 ms mono frame, in place, as [`CaptureNoise::process_frame`] takes it.
    pub(crate) fn process_frame(&mut self, samples: &mut [f32]) {
        let open = self.gate.is_open();
        if !open {
            samples.fill(0.0);
        }
        // As its first channel, which it keeps for the others.
        self.noise.process(0, samples);
        // Looked at again: it may have been shut meanwhile.
        if open && self.gate.is_open() {
            self.silent_from = None;
            self.last = samples.last().copied().unwrap_or_default();
        } else {
            let from = std::mem::take(&mut self.last);
            self.silent_from = Some(from);
            silence(samples, from);
        }
    }
}

impl CaptureProcessor for Gated {
    fn initialize(&mut self, sample_rate_hz: i32, num_channels: i32) {
        self.noise.initialize(sample_rate_hz, num_channels);
    }

    fn process(&mut self, channel: usize, samples: &mut [f32]) {
        if channel == 0 {
            self.process_frame(samples);
        } else if let Some(from) = self.silent_from {
            silence(samples, from);
        } else {
            self.noise.process(channel, samples);
        }
    }
}

/// Silence in place of `samples`, reached from `from` in the first half of them (5 ms) and
/// not at once, which would click. Nothing of what was in them is left.
fn silence(samples: &mut [f32], from: f32) {
    let (settling, rest) = samples.split_at_mut(samples.len() / 2);
    let steps = settling.len() as f32;
    for (i, sample) in settling.iter_mut().enumerate() {
        *sample = from * (0.5 + 0.5 * (PI * (i + 1) as f32 / steps).cos());
    }
    rest.fill(0.0);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::noise::clock::TestClock;
    use crate::noise::gain_tests::{QUIET, loudness, sentence};
    use crate::noise::tests::offloaded_dfn3;
    use crate::noise::{FRAME, IN_A_CALL, RATE};

    /// A sample louder than this is someone speaking.
    const LOUD: f32 = 2_000.0;

    /// Loud, and not at zero where one piece ends and the next begins.
    fn tone(n: usize) -> Vec<f32> {
        let at = |i: usize| (n * FRAME + i) as f32 / RATE as f32;
        let wave = |i| (std::f32::consts::TAU * 433.0 * at(i)).sin() * 8_000.0;
        (0..FRAME).map(wave).collect()
    }

    fn gated() -> (Gated, Gate) {
        let gate = Gate::default();
        let (noise, _control) = CaptureNoise::new(None);
        (Gated::new(noise, gate.clone()), gate)
    }

    /// What comes out of the tone's piece `n`.
    fn through(gated: &mut Gated, n: usize) -> Vec<f32> {
        let mut piece = tone(n);
        gated.process_frame(&mut piece);
        piece
    }

    fn largest_step(samples: &[f32]) -> f32 {
        let steps = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        steps.fold(0.0, f32::max)
    }

    #[test]
    fn it_lets_nothing_by_from_the_moment_its_shut_until_its_open() {
        let (mut gated, gate) = gated();
        assert_eq!(through(&mut gated, 0), [0.0; FRAME], "shut to begin with");
        gate.set_open(true);
        assert_eq!(through(&mut gated, 1), tone(1), "unchanged");
        gate.set_open(false);
        // The same whatever is said: it holds nothing of it.
        let mut other = vec![5_000.0; FRAME];
        gated.process_frame(&mut other);
        let mut expected = vec![0.0; FRAME];
        silence(&mut expected, tone(1)[FRAME - 1]);
        assert_eq!(other, expected);
        assert_eq!(through(&mut gated, 3), [0.0; FRAME]);
        gate.set_open(true);
        assert_eq!(
            through(&mut gated, 4),
            tone(4),
            "whole, from its first sample"
        );
    }

    #[test]
    fn it_goes_silent_within_5_ms_and_without_a_click() {
        let (mut gated, gate) = gated();
        gate.set_open(true);
        let mut all = through(&mut gated, 0);
        assert!(all[FRAME - 1].abs() > 4_000.0, "loud where it's shut");
        let own = largest_step(&tone(0));
        gate.set_open(false);
        all.extend(through(&mut gated, 1));
        let most = largest_step(&all);
        assert!(
            most <= own,
            "a step of {most}, and the tone's own are {own}"
        );
        assert!(all[FRAME + FRAME / 2..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn every_channel_is_shut() {
        let (mut gated, gate) = gated();
        gated.initialize(RATE as i32, 2);
        let both = |gated: &mut Gated, n| {
            let mut channels = [tone(n), tone(n)];
            for (i, samples) in channels.iter_mut().enumerate() {
                gated.process(i, samples);
            }
            channels
        };
        gate.set_open(true);
        assert_eq!(both(&mut gated, 0), [tone(0), tone(0)]);
        gate.set_open(false);
        let [first, second] = both(&mut gated, 1);
        assert_eq!(first, second);
        assert_eq!(both(&mut gated, 2), [[0.0; FRAME]; 2]);
    }

    /// The gain hears silence while it's shut: that mustn't change what it gives.
    #[test]
    fn a_quiet_voice_is_as_loud_after_a_mute_as_before() {
        let gate = Gate::default();
        let (noise, _control) = CaptureNoise::with_clock(Some(IN_A_CALL), TestClock::still());
        let mut gated = Gated::new(noise, gate.clone());
        let mut say = || {
            let mut said = sentence(QUIET);
            said.chunks_mut(FRAME).for_each(|f| gated.process_frame(f));
            said
        };
        gate.set_open(true);
        let before = (0..10).map(|_| loudness(&say())).last().expect("said");
        assert!(before >= QUIET + 9.0, "lifted: {before:.1} dBFS");
        gate.set_open(false);
        // The first piece still settles to silence.
        say();
        for _ in 0..5 {
            assert!(say().iter().all(|s| *s == 0.0), "nothing while it's shut");
        }
        gate.set_open(true);
        let after = loudness(&say());
        eprintln!("{before:.1} dBFS before a mute, {after:.1} after");
        assert!(
            (after - before).abs() <= 2.0,
            "{before:.1}, then {after:.1}"
        );
    }

    /// Strong, as a call runs it, on a clock of its own.
    fn strong() -> (Gated, Gate, Arc<TestClock>) {
        let (gate, clock) = (Gate::default(), TestClock::still());
        let (noise, control) = CaptureNoise::with_clock(None, clock.clone());
        control.offer_dfn3(Ok(offloaded_dfn3(clock.clone())));
        control.want(true);
        (Gated::new(noise, gate.clone()), gate, clock)
    }

    /// What comes out of `pieces` of a held vowel, or of a quiet room.
    fn hears(gated: &mut Gated, vowel: bool, pieces: usize) -> Vec<f32> {
        let voice = |i: usize| {
            let at = i as f32 / RATE as f32;
            let harmonic = |h: f32| (std::f32::consts::TAU * h * 160.0 * at).sin() * 6_500.0 / h;
            (1..=12u8).map(|h| harmonic(f32::from(h))).sum()
        };
        let sample = |i: usize| match vowel {
            true => voice(i),
            false => ((i * 7_919) % 61) as f32 - 30.0,
        };
        let mut said: Vec<f32> = (0..pieces * FRAME).map(sample).collect();
        for piece in said.chunks_mut(FRAME) {
            gated.process_frame(piece);
        }
        said
    }

    fn loudest(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |most, s| most.max(s.abs()))
    }

    #[test]
    fn what_was_said_while_its_shut_doesnt_come_out_on_opening() {
        let (mut gated, gate, _) = strong();
        gate.set_open(true);
        assert!(loudest(&hears(&mut gated, true, 50)) > LOUD);
        gate.set_open(false);
        hears(&mut gated, true, 50);
        gate.set_open(true);
        let after = loudest(&hears(&mut gated, false, 20));
        assert!(after < 100.0, "{after} of it");
    }

    /// Against the two ways it can go without a gate: capture goes on while you're muted,
    /// or it stops and starts again, as libwebrtc has the device do.
    #[test]
    fn strong_lets_a_word_said_on_opening_by_as_soon_and_as_loud_as_without_it() {
        let word = |meanwhile: &dyn Fn(&mut Gated, &Gate, &TestClock)| {
            let (mut gated, gate, clock) = strong();
            gate.set_open(true);
            hears(&mut gated, false, 50);
            hears(&mut gated, true, 50);
            meanwhile(&mut gated, &gate, &clock);
            gate.set_open(true);
            let heard = hears(&mut gated, true, 20);
            let onset = heard.iter().position(|s| s.abs() > LOUD);
            let onset = onset.expect("heard") as f64 * 1000.0 / f64::from(RATE);
            let power = heard.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
            (onset, 10.0 * power.log10())
        };
        let goes_on = word(&|gated, _, _| drop(hears(gated, false, 100)));
        let stops = word(&|_, _, clock| clock.advance(Duration::from_secs(1)));
        let shut = word(&|gated, gate, _| {
            gate.set_open(false);
            hears(gated, false, 100);
        });
        let shut_and_stops = word(&|gated, gate, clock| {
            gate.set_open(false);
            hears(gated, false, 1);
            clock.advance(Duration::from_secs(1));
        });
        eprintln!(
            "a word right after an unmute, ms until it's heard and dB of it: capture goes \
             on {goes_on:.1?}, with the gate {shut:.1?}; it stops {stops:.1?}, with the \
             gate {shut_and_stops:.1?}"
        );
        for (without, with) in [(goes_on, shut), (stops, shut_and_stops)] {
            assert!(with.0 <= without.0 + 1.0, "as soon");
            assert!(with.1 >= without.1 - 0.5, "as loud");
        }
    }
}
