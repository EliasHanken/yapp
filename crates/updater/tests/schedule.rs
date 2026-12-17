//! When to check (ADR-0018, T57): a check that fails only delays the next one, a little
//! at first and then less often, and never more than the regular interval.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use yapp_updater::Schedule;

const MIN: Duration = Duration::from_secs(60);

#[test]
fn an_offline_check_retries_later() {
    let mut s = Schedule::default();
    assert_eq!(s.after_failure(), 10 * MIN);
    assert_eq!(s.after_failure(), 20 * MIN);
    assert_eq!(s.after_failure(), 40 * MIN);
    for _ in 0..20 {
        assert!(
            s.after_failure() <= Schedule::EVERY,
            "never longer than the regular wait"
        );
    }
    assert_eq!(s.after_failure(), Schedule::EVERY);
}

#[test]
fn a_check_that_worked_waits_the_regular_interval_and_resets_the_backoff() {
    let mut s = Schedule::default();
    s.after_failure();
    s.after_failure();
    assert_eq!(s.after_success(), Schedule::EVERY);
    assert_eq!(s.after_failure(), 10 * MIN, "starts over");
    assert_eq!(Schedule::EVERY, 6 * 60 * MIN);
}
