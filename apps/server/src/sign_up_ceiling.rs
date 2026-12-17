//! The instance's sign-up ceiling (beta slice 4, T51): at most so many accounts made in a
//! window, by any invite, from any address: a raid from many addresses meets it even
//! though each address is limited too. Only sign-ups that worked count: a place is held
//! while one is attempted and given back unless it's kept, so a stranger sending bad codes
//! can't use up the hour for everyone else.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::auth::RetryAfter;

#[derive(Debug)]
pub struct SignUpCeiling {
    max: usize,
    window: Duration,
    /// When each counted or held place was taken.
    taken: Mutex<VecDeque<(Instant, u64)>>,
    next: Mutex<u64>,
}

/// A place held for one sign-up: given back when dropped, unless [`Held::keep`] counts it.
#[must_use]
pub struct Held {
    ceiling: Arc<SignUpCeiling>,
    id: u64,
}

impl SignUpCeiling {
    pub fn new(max: usize, window: Duration) -> Arc<SignUpCeiling> {
        Arc::new(SignUpCeiling {
            max,
            window,
            taken: Mutex::new(VecDeque::new()),
            next: Mutex::new(0),
        })
    }

    /// Hold a place for a sign-up, or say how long until one frees up.
    pub fn hold(self: &Arc<Self>) -> Result<Held, RetryAfter> {
        let now = Instant::now();
        let mut taken = self.lock();
        while taken
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) >= self.window)
        {
            taken.pop_front();
        }
        if taken.len() >= self.max {
            let oldest = taken.front().map_or(now, |(t, _)| *t);
            let wait = self.window.saturating_sub(now.duration_since(oldest));
            return Err(RetryAfter(wait.as_secs().max(1)));
        }
        let id = {
            let mut next = self.next.lock().unwrap_or_else(|p| p.into_inner());
            *next += 1;
            *next
        };
        taken.push_back((now, id));
        Ok(Held {
            ceiling: Arc::clone(self),
            id,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<(Instant, u64)>> {
        self.taken.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Held {
    /// The sign-up worked: its place counts for the rest of the window.
    pub fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut taken = self.ceiling.lock();
        taken.retain(|(_, id)| *id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn only_kept_places_count() {
        let c = SignUpCeiling::new(2, HOUR);
        for _ in 0..10 {
            drop(c.hold().unwrap());
        }
        c.hold().unwrap().keep();
        c.hold().unwrap().keep();
        assert!(c.hold().is_err(), "two made this hour");
    }

    #[test]
    fn places_held_at_once_count_until_given_back() {
        let c = SignUpCeiling::new(1, HOUR);
        let first = c.hold().unwrap();
        assert!(c.hold().is_err(), "the one place is held");
        drop(first);
        assert!(c.hold().is_ok());
    }
}
