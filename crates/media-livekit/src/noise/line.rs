//! The line you set yourself in Settings: under it you send silence.
//!
//! It's a promise about what others hear, so nothing else may take it away. It belongs to
//! the processor and not to the volume ([`super::near`]), which may fail and be left out.
//! It judges what noise suppression left, before the volume: so it means the same however
//! far you're turned up, and whether or not the volume runs. If the line itself fails (a
//! bug), silence goes out and the call says your microphone is out of it
//! (`processor::CaptureNoise::run_line`).

/// How long it stays open after the last sound over the line, in frames: 0.6 s, so a
/// sentence isn't cut between its words.
const HOLD: u32 = 60;
/// Frames of voice it keeps back before it's said to keep you silent: some seconds of
/// talk. Much more once it let this many by, as then it's others who talk under it.
const TOO_HIGH: u32 = 200;
const HEARD: u32 = 100;
const TOO_HIGH_NOW: u32 = 1_500;
/// Each frame it lets by takes so many off that count.
const A_WORD: u32 = 10;
/// How much of the way to silence it goes for each frame: silent within about 0.1 s.
const EASE: f32 = 0.35;
/// Quieter than this it's silence.
const SHUT: f32 = 0.001;

#[derive(Debug, Default)]
pub(super) struct Line {
    /// Frames it still stays open.
    left: u32,
    /// The gain the last frame ended at; `None` before the first, which starts where it
    /// belongs: silent if it's under the line.
    gain: Option<f32>,
    /// The loudest of the last frame it judged, in PCM.
    heard: f32,
    /// Where the line is, in dBFS, and frames of a voice that may be yours it let by and
    /// kept back since it's there ([`Self::keeps_you_silent`]).
    below: Option<i8>,
    let_by: u32,
    kept_back: u32,
    #[cfg(test)]
    panics: bool,
}

impl Line {
    /// The loudest of the last frame it judged, in PCM: what a meter with the line on it
    /// should show.
    pub(super) fn heard(&self) -> f32 {
        self.heard
    }

    /// Hears a frame: it may go out if its loudest sample is over `below` dBFS, or one was
    /// lately. Without a line it always may.
    pub(super) fn judge(&mut self, below: Option<i8>, samples: &[f32]) {
        #[cfg(test)]
        assert!(!self.panics, "a bug in the line");
        if below != self.below {
            (self.below, self.let_by, self.kept_back) = (below, 0, 0);
        }
        self.heard = samples.iter().fold(0.0, |most, s| most.max(s.abs()));
        let is_over =
            below.is_none_or(|db| self.heard >= 32_768.0 * 10_f32.powf(f32::from(db) / 20.0));
        self.left = match is_over {
            true => HOLD,
            false => self.left.saturating_sub(1),
        };
    }

    /// A voice that may be yours was in the frame it judged.
    pub(super) fn is_voice(&mut self) {
        if self.left > 0 {
            self.let_by = self.let_by.saturating_add(1);
            self.kept_back = self.kept_back.saturating_sub(A_WORD);
        } else {
            self.kept_back = self.kept_back.saturating_add(1);
        }
    }

    /// Whether you talk and it lets none of it by: it's too high for you.
    pub(super) fn keeps_you_silent(&self) -> bool {
        self.kept_back
            >= if self.let_by < HEARD {
                TOO_HIGH
            } else {
                TOO_HIGH_NOW
            }
    }

    /// The microphone was shut, or stopped, until now: nothing said before it keeps the
    /// line open.
    pub(super) fn begin_anew(&mut self) {
        self.left = 0;
        self.gain = None;
    }

    /// Lets the frame it judged by, or not.
    pub(super) fn hold(&mut self, samples: &mut [f32]) {
        let from = (self.gain).unwrap_or(if self.left > 0 { 1.0 } else { 0.0 });
        let to = match (self.left > 0, from * (1.0 - EASE)) {
            (true, _) => 1.0,
            (false, less) if less < SHUT => 0.0,
            (false, less) => less,
        };
        self.gain = Some(to);
        if from == 1.0 && to == 1.0 {
            return;
        }
        // Up within the first millisecond or so: the word has begun.
        let steps = samples.len() as f32 * if to > from { 0.1 } else { 1.0 };
        for (i, sample) in samples.iter_mut().enumerate() {
            *sample *= from + (to - from) * ((i + 1) as f32 / steps).min(1.0);
        }
    }

    /// One that panics on every frame.
    #[cfg(test)]
    pub(super) fn that_panics() -> Self {
        Line {
            panics: true,
            ..Line::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(line: &mut Line, below: Option<i8>, loud: f32) -> Vec<f32> {
        let mut samples = vec![loud; 480];
        line.judge(below, &samples);
        line.hold(&mut samples);
        samples
    }

    #[test]
    fn under_the_line_its_silence_after_a_moment_and_over_it_sound_at_once() {
        // -40 dBFS is 328.
        let (mut line, below) = (Line::default(), Some(-40));
        assert_eq!(frame(&mut line, below, 400.0), [400.0; 480]);
        let between_words = frame(&mut line, below, 200.0);
        assert_eq!(between_words, [200.0; 480], "still the same sentence");
        for _ in 0..100 {
            frame(&mut line, below, 200.0);
        }
        assert_eq!(frame(&mut line, below, 200.0), [0.0; 480]);
        assert_eq!(line.heard(), 200.0, "what the meter shows");
        let word = frame(&mut line, below, 400.0);
        assert_eq!(word[48..], [400.0; 432], "whole after a millisecond");
        assert_eq!(frame(&mut line, None, 1.0), [1.0; 480], "no line");
    }

    #[test]
    fn a_fresh_one_lets_nothing_by_while_it_makes_up_its_mind() {
        let mut line = Line::default();
        assert_eq!(frame(&mut line, Some(-40), 300.0), [0.0; 480]);
        assert_eq!(
            frame(&mut Line::default(), None, 1.0),
            [1.0; 480],
            "no line"
        );
    }

    #[test]
    fn it_shuts_without_a_click() {
        let (mut line, below) = (Line::default(), Some(-40));
        frame(&mut line, below, 400.0);
        let mut all = Vec::new();
        for _ in 0..100 {
            all.extend(frame(&mut line, below, 300.0));
        }
        let steps = all.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        assert!(steps.fold(0.0, f32::max) < 1.0);
        assert_eq!(all.last(), Some(&0.0));
    }
}
