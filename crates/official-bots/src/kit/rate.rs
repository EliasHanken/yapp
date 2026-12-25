//! Counting what was done lately, so a bot keeps within what the server lets it do. In
//! memory: after a restart everyone starts afresh.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

pub const MINUTE: Duration = Duration::from_secs(60);

/// `most` at once, and one more `every` so often.
pub struct Rate {
    pub most: f64,
    pub every: Duration,
}

/// What's left of a [`Rate`]. Starts full.
#[derive(Debug, Clone, Copy, Default)]
pub struct Used {
    /// How much was used, and as of when.
    much: f64,
    at: Option<Instant>,
}

impl Used {
    pub fn now(&self, rate: &Rate) -> f64 {
        let back = self.at.map_or(0.0, |at| {
            at.elapsed().as_secs_f64() / rate.every.as_secs_f64()
        });
        (self.much - back).max(0.0)
    }

    /// Whether one can be taken.
    pub fn has_room(&self, rate: &Rate) -> bool {
        self.now(rate) + 1.0 <= rate.most
    }

    pub fn take(&mut self, rate: &Rate) {
        self.much = self.now(rate) + 1.0;
        self.at = Some(Instant::now());
    }

    /// Take one if there's room.
    pub fn try_take(&mut self, rate: &Rate) -> bool {
        let room = self.has_room(rate);
        if room {
            self.take(rate);
        }
        room
    }

    /// One that was taken wasn't used.
    pub fn give_back(&mut self, rate: &Rate) {
        self.much = (self.now(rate) - 1.0).max(0.0);
        self.at = Some(Instant::now());
    }

    /// How long until there's room.
    pub fn wait(&self, rate: &Rate) -> Duration {
        let over = self.now(rate) + 1.0 - rate.most;
        rate.every.mul_f64(over.max(0.0))
    }
}

/// When something was done in the last minute.
#[derive(Default)]
pub struct Lately(VecDeque<Instant>);

impl Lately {
    pub fn count(&mut self) {
        self.forget();
        self.0.push_back(Instant::now());
    }

    fn forget(&mut self) {
        while self.0.front().is_some_and(|at| at.elapsed() >= MINUTE) {
            self.0.pop_front();
        }
    }

    /// How long until fewer than `most` are in the last minute.
    pub fn wait(&mut self, most: usize) -> Duration {
        self.forget();
        (self.0.iter().rev().nth(most - 1))
            .map_or(Duration::ZERO, |at| MINUTE.saturating_sub(at.elapsed()))
    }
}
