//! What a row runs from and until (`PanelRow::runs`).

use time::Duration;
use yapp_protocol::panels::Runs;

use crate::text::Wrong;

/// The longest something may run.
pub const LONGEST: Duration = Duration::days(365);

/// What's wrong with how long it goes on, which is where it ends.
pub(crate) fn length_ok(runs: &Runs) -> Result<(), Wrong> {
    let long = runs.until - runs.from;
    if long <= Duration::ZERO {
        let what = "This doesn't end after it begins.";
        return Err(Wrong::new(what, what, "Use a moment after `from`."));
    }
    if long > LONGEST {
        let what = "This goes on for more than a year.";
        let fix = "Use a year at most, or show the moment with `at`.";
        return Err(Wrong::new(what, what, fix));
    }
    Ok(())
}
