//! When a tile says that someone's connection isn't good: once it has been worse for a
//! while, and until it has been better for longer. A hiccup shows nothing, and a sign
//! doesn't come and go.

use std::time::{Duration, Instant};

use yapp_client_core::call::CallQuality;

use crate::voice::signal;

/// How long it has to be worse before a tile says so.
const WORSE_FOR: Duration = Duration::from_secs(3);
/// How long it has to be better before the tile says that.
const BETTER_FOR: Duration = Duration::from_secs(10);

/// One person's connection, as their tile says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Steady {
    shown: CallQuality,
    /// It's been another than that since then, all the time on the same side of it; and
    /// the nearest to it that it was.
    turning: Option<(CallQuality, Instant)>,
}

impl Default for Steady {
    fn default() -> Self {
        Steady {
            shown: CallQuality::Good,
            turning: None,
        }
    }
}

impl Steady {
    /// What the tile says: nothing of a good one.
    pub(super) fn sign(self) -> Option<CallQuality> {
        (self.shown != CallQuality::Good).then_some(self.shown)
    }

    /// It's `quality` at `now`. Not measured (someone who hasn't been heard for a while)
    /// is no reason for a sign: it goes as if the connection were good.
    pub(super) fn next(self, quality: Option<CallQuality>, now: Instant) -> Steady {
        let is = quality.unwrap_or(CallQuality::Good);
        let worse = |a, b| signal(a).bars < signal(b).bars;
        if is == self.shown {
            return Steady {
                turning: None,
                ..self
            };
        }
        let on_this_side = |(nearest, _): &(CallQuality, Instant)| {
            worse(*nearest, self.shown) == worse(is, self.shown)
        };
        let (nearest, since) = match self.turning.filter(on_this_side) {
            Some((nearest, since)) => {
                let nearer = worse(is, nearest) != worse(is, self.shown) && is != nearest;
                (if nearer { is } else { nearest }, since)
            }
            None => (is, now),
        };
        let wait = match worse(is, self.shown) {
            true => WORSE_FOR,
            false => BETTER_FOR,
        };
        match now.saturating_duration_since(since) >= wait {
            true => Steady {
                shown: nearest,
                turning: None,
            },
            false => Steady {
                turning: Some((nearest, since)),
                ..self
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: Option<CallQuality> = Some(CallQuality::Good);
    const FAIR: Option<CallQuality> = Some(CallQuality::Fair);
    const POOR: Option<CallQuality> = Some(CallQuality::Poor);

    /// What the tile says after each of `seconds`, one sample a second.
    fn said(seconds: &[Option<CallQuality>]) -> Vec<Option<CallQuality>> {
        let start = Instant::now();
        let mut steady = Steady::default();
        let mut said = Vec::new();
        for (second, quality) in (0..).zip(seconds) {
            steady = steady.next(*quality, start + Duration::from_secs(second));
            said.push(steady.sign());
        }
        said
    }

    #[test]
    fn a_hiccup_shows_nothing_and_what_stays_does() {
        assert_eq!(said(&[GOOD, POOR, POOR, POOR, GOOD, POOR]), [None; 6]);
        assert_eq!(said(&[GOOD, FAIR, FAIR, FAIR, FAIR])[3..], [None, FAIR]);
    }

    #[test]
    fn the_sign_stays_until_it_has_been_good_for_longer() {
        let mut seconds = vec![POOR; 4];
        seconds.extend([GOOD; 9]);
        seconds.push(POOR);
        seconds.extend([GOOD; 11]);
        let said = said(&seconds);
        assert_eq!(
            said[3..24],
            [POOR; 21],
            "good for nine seconds, then for ten"
        );
        assert_eq!(said[24], None);
    }

    #[test]
    fn it_says_no_more_than_it_was_all_the_while() {
        // Poor only for a moment: weak is what it was for three seconds.
        assert_eq!(said(&[FAIR, FAIR, FAIR, POOR])[3], FAIR);
        assert_eq!(said(&[POOR, FAIR, POOR, POOR])[3], FAIR);
        // And from there it takes three more.
        let on = said(&[FAIR, FAIR, FAIR, FAIR, POOR, POOR, POOR, POOR]);
        assert_eq!(on[6..], [FAIR, POOR]);
        // Better, but not good yet.
        let mut better = vec![POOR; 4];
        better.extend([GOOD; 5]);
        better.extend([FAIR; 6]);
        assert_eq!(said(&better)[13..], [POOR, FAIR]);
    }

    #[test]
    fn someone_not_heard_any_more_loses_the_sign_as_if_it_were_good() {
        let mut seconds = vec![POOR; 4];
        seconds.extend([None; 11]);
        let said = said(&seconds);
        assert_eq!((said[13], said[14]), (POOR, None));
    }
}
