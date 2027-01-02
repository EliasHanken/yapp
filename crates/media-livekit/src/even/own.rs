//! Your own volume for one person, after they've been evened out: or that would undo it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use super::turn::Turn;

/// Turns one track of someone's voice to the volume you chose for them.
#[derive(Debug)]
pub(super) struct Own {
    /// What it goes to, in percent: 0 while they're silent for you. Set from outside.
    at: Arc<AtomicU8>,
    /// The gain the last frame ended at.
    was: f32,
    turn: Turn,
}

impl Own {
    /// Starts there, so someone muted isn't heard for a moment first.
    pub(super) fn new(at: Arc<AtomicU8>) -> Self {
        let was = gain(&at);
        Own {
            at,
            was,
            turn: Turn::default(),
        }
    }

    /// They're to be silent for you: muted, turned all the way down, or you're deafened.
    pub(super) fn is_silent(&self) -> bool {
        gain(&self.at) == 0.0
    }

    /// One 10 ms frame, in place, its `channels` interleaved, at `part` of your volume (from 0
    /// to 1). A change goes evenly over one frame, as a jump would click. At all of 100 % the
    /// frame stays exactly as it came.
    pub(super) fn process(&mut self, part: f32, channels: usize, samples: &mut [i16]) {
        if channels == 0 {
            return;
        }
        let to = gain(&self.at) * part;
        let from = std::mem::replace(&mut self.was, to);
        if from == 1.0 && to == 1.0 && self.turn.is_idle() {
            return;
        }
        self.turn.turn(from, to, channels, samples);
    }
}

fn gain(percent: &AtomicU8) -> f32 {
    f32::from(percent.load(Ordering::Relaxed)) / 100.0
}
