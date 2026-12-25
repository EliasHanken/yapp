//! What's said and held back until it may go out, one piece behind the other.

use std::collections::VecDeque;

use crate::noise::RATE;

/// The most that's held back, in samples: more than anything waits for. Set aside once, as
/// nothing may be on the thread that captures.
const MOST: usize = RATE as usize * 3 / 2;

pub(super) struct Line(VecDeque<f32>);

impl Line {
    pub(super) fn new() -> Self {
        Line(VecDeque::with_capacity(MOST))
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `piece` waits behind what waits already. With no more room the oldest goes, unsaid.
    pub(super) fn join(&mut self, piece: &[f32]) {
        if piece.len() > MOST {
            return;
        }
        let over = (self.0.len() + piece.len()).saturating_sub(MOST);
        self.0.drain(..over);
        self.0.extend(piece);
    }

    /// The oldest goes out in place of `piece`; `false` if there's none.
    pub(super) fn leave(&mut self, piece: &mut [f32]) -> bool {
        if self.0.len() < piece.len() {
            // Pieces are all as long, unless the microphone was changed for another.
            self.0.clear();
            return false;
        }
        let oldest = self.0.drain(..piece.len());
        for (sample, held) in piece.iter_mut().zip(oldest) {
            *sample = held;
        }
        true
    }
}
