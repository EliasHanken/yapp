//! Whether anything comes of a program's sound. On one real PC Windows gave only silence of
//! what was played on a Bluetooth headset, and said nothing of it, while it gave the same
//! program's sound on a screen's output (docs/plans/2026-12-26-listen-together.md, section 4).

use std::time::{Duration, Instant};

use yapp_client_core::call::Unheard;

/// The program plays for this long and nothing was ever heard: the person is told, as on macOS.
const NOTHING_COMES: Duration = Duration::from_secs(5);

/// Windows' silence isn't all zeros: it rounds with a noise of this much.
const NOISE: u16 = 1;

#[derive(Default)]
pub(super) struct Hearing {
    /// Something came, so it works: from then on a silence is the program's own.
    pub heard: bool,
    plays_since: Option<Instant>,
    said: Option<Unheard>,
}

impl Hearing {
    pub(super) fn takes(&mut self, samples: &[i16]) {
        self.heard = self.heard || samples.iter().any(|s| s.unsigned_abs() > NOISE);
    }

    /// The program `plays` as of `now`, or is paused. What there is to tell the person, when
    /// that has changed.
    pub(super) fn look(&mut self, plays: bool, now: Instant) -> Option<Option<Unheard>> {
        match plays && !self.heard {
            true => _ = self.plays_since.get_or_insert(now),
            false => self.plays_since = None,
        }
        let long = self.plays_since.is_some_and(|at| now - at >= NOTHING_COMES);
        let unheard = long.then_some(Unheard::NothingComes);
        (std::mem::replace(&mut self.said, unheard) != unheard).then_some(unheard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTHING: Option<Option<Unheard>> = Some(Some(Unheard::NothingComes));

    #[test]
    fn a_program_that_plays_while_nothing_comes_is_said_once_until_something_does() {
        let (mut hearing, from) = (Hearing::default(), Instant::now());
        let at = |secs| from + Duration::from_secs(secs);
        for (secs, says) in [(0, None), (4, None), (5, NOTHING), (6, None)] {
            hearing.takes(&[0, 1, -1, 0]);
            assert_eq!(hearing.look(true, at(secs)), says, "after {secs} s");
        }
        hearing.takes(&[0, -2]);
        assert_eq!(hearing.look(true, at(7)), Some(None));
        hearing.takes(&[0; 4]);
        assert_eq!(hearing.look(true, at(60)), None, "a quiet passage");
    }

    #[test]
    fn a_paused_program_is_silent_by_itself() {
        let (mut hearing, from) = (Hearing::default(), Instant::now());
        let at = |secs| from + Duration::from_secs(secs);
        assert_eq!(hearing.look(true, at(0)), None);
        assert_eq!(hearing.look(false, at(60)), None);
        assert_eq!(hearing.look(true, at(61)), None, "it counts anew");
        assert_eq!(hearing.look(true, at(66)), NOTHING);
        assert_eq!(hearing.look(false, at(67)), Some(None));
    }
}
