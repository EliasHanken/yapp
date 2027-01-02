//! Where each person's voice is to come from, and whether it does.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Everyone's places in the call, by identity. Only on this computer, and never kept.
#[derive(Debug, Default)]
pub(super) struct Places {
    /// Off, everyone is in the middle, as loud and as plain as they come.
    on: Arc<AtomicBool>,
    people: Mutex<HashMap<String, Arc<AtomicU32>>>,
}

/// One person's: read on the playout thread, for each frame.
#[derive(Debug)]
pub(super) struct Place {
    on: Arc<AtomicBool>,
    /// Degrees to the right, as an `f32`'s bits.
    at: Arc<AtomicU32>,
}

impl Places {
    /// The place of `identity`, as it changes: in the middle until it's set.
    pub(super) fn of(&self, identity: &str) -> Place {
        let mut people = self.people.lock().unwrap_or_else(PoisonError::into_inner);
        Place {
            on: self.on.clone(),
            at: people.entry(identity.to_owned()).or_default().clone(),
        }
    }

    /// Another call: nobody has a place yet.
    pub(super) fn forget(&self) {
        let mut people = self.people.lock().unwrap_or_else(PoisonError::into_inner);
        people.clear();
    }

    /// Use the places, or play everyone in the middle: they glide there, in a call too.
    // Nothing in the app does yet: the switch and the tiles come after the trial (#1160).
    #[cfg(test)]
    pub(super) fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    /// Hear `identity` from `angle` degrees to the right; less than 0 is to the left.
    #[cfg(test)]
    pub(super) fn put(&self, identity: &str, angle: f32) {
        let at = self.of(identity).at;
        at.store(angle.to_bits(), Ordering::Relaxed);
    }
}

impl Place {
    /// Degrees to the right, now.
    pub(super) fn now(&self) -> f32 {
        if !self.on.load(Ordering::Relaxed) {
            return 0.0;
        }
        let at = f32::from_bits(self.at.load(Ordering::Relaxed));
        // What's no number is nowhere, and a voice from there would be silent.
        if at.is_nan() { 0.0 } else { at }
    }

    /// As if set from outside, without the lookup.
    #[cfg(test)]
    pub(super) fn look_at(&self, angle: f32, on: bool) {
        self.at.store(angle.to_bits(), Ordering::Relaxed);
        self.on.store(on, Ordering::Relaxed);
    }
}
