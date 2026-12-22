//! Speech played faster with its pitch kept (WSOLA): pieces of the sound are laid over
//! each other closer than they were, each moved a little so its waves fall on those of
//! the piece before.

/// How much each step makes: 15 ms. A piece is twice that, fading in and then out.
const STEP: usize = 720;
/// How far a piece may move either way to fit, 7.5 ms: both ways together hold one wave
/// of a deep voice (80 Hz).
const REACH: usize = 360;
/// The first look for the best fit takes every fourth place and sample.
const COARSE: usize = 4;

pub(super) struct Tempo {
    speed: f64,
    /// The sound still needed, and its true end once that's known: it's read as silence
    /// from there.
    sound: Vec<f32>,
    end: Option<usize>,
    /// Where in `sound` the next piece should start by the speed alone.
    due: f64,
    /// Where it would start to go on exactly where the last one left off.
    onward: usize,
}

impl Tempo {
    pub(super) fn new(speed: f64) -> Tempo {
        Tempo {
            speed,
            sound: Vec::new(),
            end: None,
            due: 0.0,
            onward: 0,
        }
    }

    /// From the next step on.
    pub(super) fn set_speed(&mut self, speed: f64) {
        self.speed = speed;
    }

    pub(super) fn push(&mut self, sound: &[f32]) {
        self.sound.extend_from_slice(sound);
    }

    /// Nothing more comes.
    pub(super) fn end(&mut self) {
        self.end.get_or_insert(self.sound.len());
    }

    /// Whether [`Self::end`] was called.
    pub(super) fn has_ended(&self) -> bool {
        self.end.is_some()
    }

    /// One step more into `out`; false when it needs more sound, or has given it all.
    pub(super) fn step(&mut self, out: &mut Vec<f32>) -> bool {
        let due = self.due.round() as usize;
        if self.end.is_some_and(|end| due >= end) {
            return false;
        }
        let needed = (due + REACH).max(self.onward) + 2 * STEP;
        if self.sound.len() < needed {
            if self.end.is_none() {
                return false;
            }
            self.sound.resize(needed, 0.0);
        }
        // At normal speed it simply goes on, and nothing is changed.
        let start = match self.speed == 1.0 && self.onward.abs_diff(due) <= REACH {
            true => self.onward,
            false => self.best_fit(due),
        };
        let (leaving, coming) = (&self.sound[self.onward..], &self.sound[start..]);
        let pairs = leaving.iter().zip(coming).take(STEP).enumerate();
        out.extend(pairs.map(|(i, (leaving, coming))| {
            let there = (i as f32 + 0.5) / STEP as f32;
            leaving + (coming - leaving) * there
        }));
        self.onward = start + STEP;
        self.due += STEP as f64 * self.speed;
        self.forget();
        true
    }

    /// The start around `due` whose sound is most like what would come next.
    fn best_fit(&self, due: usize) -> usize {
        let onward = &self.sound[self.onward..][..STEP];
        let best = |places: &mut dyn Iterator<Item = usize>, every: usize, first: usize| {
            let fit = |start: usize| likeness(onward, &self.sound[start..][..STEP], every);
            let mut best = (fit(first), first);
            for start in places {
                let fits = fit(start);
                if fits > best.0 {
                    best = (fits, start);
                }
            }
            best.1
        };
        let around = |at: usize, reach: usize| at.saturating_sub(reach)..=at + reach;
        let near = best(&mut around(due, REACH).step_by(COARSE), COARSE, due);
        let reach = (due + REACH - near).min(COARSE - 1);
        best(
            &mut (near.saturating_sub(COARSE - 1)..=near + reach),
            1,
            near,
        )
    }

    /// Let go of the sound no later piece can start in.
    fn forget(&mut self) {
        let due = (self.due as usize).saturating_sub(REACH);
        let done = due.min(self.onward).min(self.sound.len());
        self.sound.drain(..done);
        self.due -= done as f64;
        self.onward -= done;
        self.end = self.end.map(|end| end.saturating_sub(done));
    }
}

/// How alike two sounds are whatever their loudness, looking at every `every`th sample.
fn likeness(a: &[f32], b: &[f32], every: usize) -> f32 {
    let (mut both, mut loud) = (0.0, 0.0);
    for (a, b) in a.iter().zip(b).step_by(every) {
        both += a * b;
        loud += b * b;
    }
    both / (loud + 1e-9).sqrt()
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    const RATE: f32 = 48_000.0;

    /// `sound` at `speed`, given in the pieces a decoder gives.
    fn played(sound: &[f32], speed: f64) -> Vec<f32> {
        let mut tempo = Tempo::new(speed);
        let mut out = Vec::new();
        for piece in sound.chunks(960) {
            tempo.push(piece);
            while tempo.step(&mut out) {}
            assert!(tempo.sound.len() < 10_000, "it keeps only what it needs");
        }
        tempo.end();
        while tempo.step(&mut out) {}
        out
    }

    fn tone(hertz: f32) -> Vec<f32> {
        (0..96_000)
            .map(|i| (TAU * hertz * i as f32 / RATE).sin() * 0.5)
            .collect()
    }

    /// How many waves a second.
    fn pitch(sound: &[f32]) -> f32 {
        let rises = sound.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
        rises.count() as f32 * RATE / sound.len() as f32
    }

    #[test]
    fn at_normal_speed_it_is_the_same_sound() {
        let sound = tone(200.0);
        let out = played(&sound, 1.0);
        assert!(out.len() - sound.len() < STEP);
        assert!(sound.iter().zip(&out).all(|(a, b)| (a - b).abs() < 1e-6));
        assert!(played(&[], 1.0).is_empty());
    }

    #[test]
    fn faster_is_shorter_and_no_higher() {
        // A deep voice, a high one, and a whistle.
        for hertz in [80.0, 210.0, 1_000.0] {
            for speed in [1.5, 2.0] {
                let out = played(&tone(hertz), speed);
                let length = out.len() as f32 / 96_000.0;
                assert!((length - 1.0 / speed as f32).abs() < 0.02, "{length}");
                let pitch = pitch(&out);
                assert!((pitch / hertz - 1.0).abs() < 0.02, "{hertz} Hz: {pitch}");
                // Pieces that don't fit would cancel each other out in places.
                let quietest = (out[..out.len() - 2 * STEP].chunks(600))
                    .map(|c| c.iter().fold(0.0, |most: f32, s| most.max(s.abs())))
                    .fold(1.0, f32::min);
                assert!(quietest > 0.4, "{hertz} Hz at {speed}: {quietest}");
            }
        }
    }

    #[test]
    fn the_speed_can_change_on_the_way() {
        let sound = tone(210.0);
        let mut tempo = Tempo::new(1.0);
        tempo.push(&sound);
        tempo.end();
        let mut out = Vec::new();
        while out.len() < 48_000 {
            assert!(tempo.step(&mut out));
        }
        tempo.set_speed(2.0);
        while tempo.step(&mut out) {}
        assert!(out.len().abs_diff(72_000) < 2 * STEP, "{}", out.len());
        assert!((pitch(&out) / 210.0 - 1.0).abs() < 0.02);
    }
}
