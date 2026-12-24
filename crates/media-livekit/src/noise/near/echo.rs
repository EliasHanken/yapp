//! How dry talk sounds: whether a voice came straight to the microphone, or across a room
//! with the room's echo on it.
//!
//! A voice is made of pulses, 100 or 200 a second, shaped by the mouth. Taking the shape
//! out again (linear prediction) leaves the pulses. Close by they stand out: most of the
//! time there's little, and then a spike. Across a room each comes with hundreds of
//! echoes, which fill in between them until it looks like noise. How spiky it is, is its
//! kurtosis: 3 for noise, about 4 for someone 2 m away, over 7 at half a metre.
//!
//! This is about the room, not the voice: it doesn't say who talks, and nothing of it is
//! kept.

/// The rate it looks at, about, in Hz: enough for the pulses, and cheap.
const RATE: u32 = 12_000;
/// How much it looks at, in frames: 150 ms.
const FRAMES: usize = 15;
/// How much of the mouth's shape is taken out: one number for each kHz, and a few.
const ORDER: usize = 12;

#[derive(Debug, Default)]
pub(super) struct Echo {
    /// How many samples make one here.
    every: usize,
    /// How many of ours a frame has.
    frame: usize,
    /// The last [`FRAMES`], the newest last.
    recent: Vec<f32>,
}

impl Echo {
    /// For sound at `rate`. Allocates.
    pub(super) fn at(rate: u32) -> Echo {
        let every = ((rate + RATE / 2) / RATE).max(1) as usize;
        let frame = (rate / 100) as usize / every;
        Echo {
            every,
            frame,
            recent: vec![0.0; frame * FRAMES],
        }
    }

    /// One frame.
    pub(super) fn hear(&mut self, samples: &[f32]) {
        if self.frame == 0 {
            return;
        }
        self.recent.copy_within(self.frame.., 0);
        let newest = self.recent.len() - self.frame;
        for (slot, some) in self.recent[newest..]
            .iter_mut()
            .zip(samples.chunks_exact(self.every))
        {
            *slot = some.iter().sum();
        }
    }

    /// How dry the last 150 ms were, as the logarithm of the kurtosis. About 10 µs.
    pub(super) fn dryness(&self) -> f32 {
        let x = &self.recent;
        if x.len() <= ORDER {
            return 0.0;
        }
        let mut alike = [0.0_f64; ORDER + 1];
        for (lag, sum) in alike.iter_mut().enumerate() {
            let both = x[lag..].iter().zip(x);
            *sum = both.map(|(a, b)| f64::from(a * b)).sum();
        }
        // A little noise, so that silence doesn't divide by nothing.
        alike[0] = alike[0] * 1.0001 + 1e-9;
        let shape = predictor(&alike);
        let (mut squares, mut fourths) = (0.0_f64, 0.0_f64);
        for window in x.windows(ORDER + 1) {
            // The window's last sample, less what the ones before it say it should be.
            let left: f32 = window.iter().rev().zip(&shape).map(|(x, a)| x * a).sum();
            let square = f64::from(left * left);
            squares += square;
            fourths += square * square;
        }
        let count = (x.len() - ORDER) as f64;
        let kurtosis = count * fourths / (squares * squares + 1e-9);
        kurtosis.max(1.0).ln() as f32
    }
}

/// The filter that takes out what each sample shares with the ones before (Levinson and
/// Durbin's recursion).
fn predictor(alike: &[f64; ORDER + 1]) -> [f32; ORDER + 1] {
    let mut filter = [0.0_f64; ORDER + 1];
    filter[0] = 1.0;
    let mut left = alike[0];
    for i in 1..=ORDER {
        let sum: f64 = (0..i).map(|j| filter[j] * alike[i - j]).sum();
        let reflected = -sum / left;
        let was = filter;
        for j in 1..=i {
            filter[j] = was[j] + reflected * was[i - j];
        }
        left *= 1.0 - reflected * reflected;
    }
    filter.map(|a| a as f32)
}

/// The most looks it remembers.
const LOOKS: usize = 20;
/// Under this a voice echoes, whoever's it is; and until yours is known, a little less.
const ECHOES: f32 = 5.2;
const ECHOES_AT_FIRST: f32 = 4.8;
/// Someone across a room. Halfway between that and you is where near and far part.
const ACROSS: f32 = 4.2;
const PARTS_AT_FIRST: f32 = 5.4;
/// Looks at your own voice until its dryness is known, and how many it's averaged over.
const KNOWN: f32 = 20.0;
const AVERAGED: f32 = 200.0;
/// When your own voice is no drier than this, nobody can be told from you.
const CANT_TELL: f32 = 5.6;
/// Dry enough that it may be you, over so many looks: the fewer, the drier. As a share of
/// where near and far part. This is the dial between the two mistakes: higher turns the
/// people around you down more of the time, and more of your own soft words with them.
const NEAR: [(usize, f32); 4] = [(3, 1.25), (6, 1.05), (12, 0.84), (20, 0.80)];
/// How much over [`ECHOES`] is dry without a doubt.
const SURELY: f32 = 1.1;

/// What looks at the talk lately say of where it comes from, next to your own voice.
/// Each is a kurtosis as a logarithm ([`Echo::dryness`]), so one spike doesn't decide.
#[derive(Debug, Default)]
pub(super) struct Room {
    /// The latest looks, the newest last, and how many there are.
    looks: [f32; LOOKS],
    count: usize,
    /// How dry your own voice is here, and from how many looks.
    yours: f32,
    yours_looks: f32,
}

impl Room {
    pub(super) fn look(&mut self, dryness: f32) {
        self.looks.copy_within(1.., 0);
        self.looks[LOOKS - 1] = dryness;
        self.count = (self.count + 1).min(LOOKS);
    }

    /// Someone else may talk from here on.
    pub(super) fn forget_looks(&mut self) {
        self.count = 0;
    }

    /// A look was at your own voice.
    pub(super) fn is_yours(&mut self, dryness: f32) {
        self.yours_looks = (self.yours_looks + 1.0).min(AVERAGED);
        self.yours += (dryness - self.yours) / self.yours_looks;
    }

    /// Whether the last `looks` echo. No, if there weren't that many.
    pub(super) fn echoes(&self, looks: usize) -> bool {
        self.dryness(looks).is_some_and(|d| d < self.far())
    }

    /// Whether as many looks as there are, a second's at best, echo.
    pub(super) fn echoes_for_long(&self) -> bool {
        let looks = [20, 12, 6].into_iter().find(|n| self.count >= *n);
        looks.is_some_and(|n| self.echoes(n))
    }

    pub(super) fn is_surely_dry(&self) -> bool {
        self.dryness(LOOKS).is_some_and(|d| d > self.far() * SURELY)
    }

    /// Whether it's dry enough that it may be you.
    pub(super) fn may_be_near(&self) -> bool {
        let parts = self.parts();
        NEAR.iter()
            .any(|(looks, share)| self.dryness(*looks).is_some_and(|d| d > parts * share))
    }

    /// Whether your own voice is dry enough here to tell others from it.
    pub(super) fn can_tell(&self) -> bool {
        !self.is_known() || self.yours.exp() >= CANT_TELL
    }

    fn dryness(&self, looks: usize) -> Option<f32> {
        let last = &self.looks[LOOKS - looks..];
        (self.count >= looks).then(|| (last.iter().sum::<f32>() / looks as f32).exp())
    }

    fn is_known(&self) -> bool {
        self.yours_looks >= KNOWN
    }

    /// Between near and far.
    fn parts(&self) -> f32 {
        match self.is_known() {
            true => (self.yours.exp() * ACROSS).sqrt(),
            false => PARTS_AT_FIRST,
        }
    }

    fn far(&self) -> f32 {
        match self.is_known() {
            true => self.parts().min(ECHOES),
            false => ECHOES_AT_FIRST,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::tests::across_a_room;

    /// Pulses 120 times a second through a mouth's shape.
    fn talk(rate: u32) -> Vec<f32> {
        let (turn, mut was) = (std::f32::consts::TAU * 700.0 / rate as f32, (0.0, 0.0));
        (0..rate / 2)
            .map(|i| {
                let pulse = if i % (rate / 120) == 0 { 8_000.0 } else { 0.0 };
                let y = pulse + 2.0 * 0.95 * turn.cos() * was.0 - 0.95 * 0.95 * was.1;
                was = (y, was.0);
                y + ((i * 7_919) % 7) as f32 - 3.0
            })
            .collect()
    }

    fn dryness(rate: u32, talk: &[f32]) -> f32 {
        let mut echo = Echo::at(rate);
        for frame in talk.chunks_exact((rate / 100) as usize) {
            echo.hear(frame);
        }
        echo.dryness().exp()
    }

    #[test]
    fn a_voice_close_by_is_dry_and_one_across_a_room_isnt_at_any_rate() {
        for rate in [16_000, 44_100, 48_000, 96_000] {
            let talk = talk(rate);
            let close = dryness(rate, &talk);
            let far = dryness(rate, &across_a_room(&talk, rate));
            eprintln!("{rate} Hz: {close:.1} close by, {far:.1} across a room");
            assert!(close > 8.0, "{rate} Hz: {close}");
            assert!(far < 5.0, "{rate} Hz: {far}");
        }
    }

    #[test]
    fn silence_and_no_rate_say_nothing() {
        assert!(Echo::default().dryness() == 0.0);
        let mut echo = Echo::at(48_000);
        echo.hear(&[0.0; 480]);
        assert!(echo.dryness().is_finite());
    }
}
