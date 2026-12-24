//! Shorter times alone in a call, for dev builds only: with `YAPP_TEST_ALONE` set to a
//! number of seconds, you leave a call that long after you're alone in it, whether anyone
//! was there or not, and are told for the last half of it. Release builds don't read it.

use std::time::Duration;

use yapp_client_core::AloneTimes;

/// The variable that says how long.
pub(crate) const VAR: &str = "YAPP_TEST_ALONE";

/// The times `value` (of [`VAR`]) asks for; the usual ones without it.
pub(crate) fn times(value: Option<&str>) -> Result<AloneTimes, String> {
    let usual = AloneTimes::default();
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(usual);
    };
    match value.parse().map(Duration::from_secs) {
        Ok(alone) if !alone.is_zero() => Ok(AloneTimes {
            others_left: alone,
            nobody_came: alone,
            told_for: usual.told_for.min(alone / 2),
        }),
        _ => Err(format!(
            "{VAR}={value:?}: use a number of seconds (or leave it unset)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_shortens_them_and_nothing_else_is_taken() {
        for off in [None, Some(""), Some(" ")] {
            assert_eq!(times(off), Ok(AloneTimes::default()));
        }
        let short = times(Some("20")).expect("a number");
        assert_eq!(short.others_left, Duration::from_secs(20));
        assert_eq!(short.nobody_came, Duration::from_secs(20));
        assert_eq!(short.told_for, Duration::from_secs(10));
        let longer = times(Some("90")).expect("a number");
        assert_eq!(longer.told_for, Duration::from_secs(30));
        assert!(times(Some("0")).is_err());
        assert!(times(Some("soon")).is_err());
    }
}
