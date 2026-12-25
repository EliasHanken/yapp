//! What a row runs from and until ([`super::Row::runs`]): how far it is for older apps, and
//! what the server would say of it.

use time::{Duration, OffsetDateTime};
use yapp_protocol::panels::Runs;

/// The longest something may run.
const LONGEST: Duration = Duration::days(365);

/// How far `runs` is at `now`, for an app that doesn't move the bar by itself. In tenths, so
/// that a page drawn again a moment later is still the same page and isn't sent again.
pub(super) fn still_bar(runs: &Runs, now: OffsetDateTime) -> u8 {
    let all = (runs.until - runs.from).as_seconds_f64();
    let over = (now - runs.from).as_seconds_f64();
    if all <= 0.0 {
        return 0;
    }
    ((over / all).clamp(0.0, 1.0) * 10.0) as u8 * 10
}

/// What's wrong with how long it goes on, and what to do.
pub(super) fn wrong_length(runs: &Runs) -> Option<(&'static str, &'static str)> {
    let long = runs.until - runs.from;
    if long <= Duration::ZERO {
        let what = "This doesn't end after it begins.";
        return Some((what, "Use a moment after `from`."));
    }
    let fix = "Use a year at most, or show the moment with `at`.";
    (long > LONGEST).then_some(("This goes on for more than a year.", fix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_app_gets_how_far_it_is_in_tenths() {
        let from = OffsetDateTime::UNIX_EPOCH;
        let runs = Runs {
            from,
            until: from + Duration::seconds(200),
        };
        let at = |seconds| still_bar(&runs, from + Duration::seconds(seconds));
        assert_eq!(
            [-5, 0, 19, 20, 199, 200, 900].map(at),
            [0, 0, 0, 10, 90, 100, 100]
        );
        let backwards = Runs { from, until: from };
        assert_eq!(still_bar(&backwards, from), 0);
    }
}
