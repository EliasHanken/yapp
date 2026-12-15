//! Levels for the input meter: how loud a block of samples is, where that sits on the
//! meter, and the threshold a point on the meter stands for. The meter runs from
//! [`FLOOR_DB`] (silence, for its purposes) to 0 dBFS, evenly in decibels, so the
//! threshold you drag on it is the one stored.

use std::time::Duration;

use yapp_client_core::{THRESHOLD_MAX_DB, THRESHOLD_MIN_DB};

/// The bottom of the meter, in dBFS: anything quieter shows as nothing.
pub const FLOOR_DB: f32 = THRESHOLD_MIN_DB as f32;

/// How fast the meter falls after a sound, in dB a second: fast enough to follow
/// speech, slow enough to read.
const FALL_DB_PER_SECOND: f32 = 30.0;

/// The loudest sample, from 0 to 1.
pub fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0_f32, |m, s| m.max(s.abs())).min(1.0)
}

/// `amplitude` (0 to 1) in dBFS, down to [`FLOOR_DB`].
pub fn db(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        return FLOOR_DB;
    }
    (20.0 * amplitude.log10()).clamp(FLOOR_DB, 0.0)
}

/// Where `db` sits on the meter, from 0 (floor) to 1 (full scale).
pub fn fraction(db: f32) -> f32 {
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

/// The threshold at `fraction` of the meter, in whole dB.
pub fn threshold_at(fraction: f32) -> i8 {
    let db = (FLOOR_DB + fraction.clamp(0.0, 1.0) * -FLOOR_DB).round();
    // In range by the clamp above: -60 to 0.
    (db as i8).clamp(THRESHOLD_MIN_DB, THRESHOLD_MAX_DB)
}

/// What the meter shows now: `heard` (the loudest since it was last drawn) if that's
/// louder, else what it showed `elapsed` ago, falling.
pub fn falling(shown: f32, heard: f32, elapsed: Duration) -> f32 {
    let fallen = (shown - FALL_DB_PER_SECOND * elapsed.as_secs_f32()).max(FLOOR_DB);
    heard.max(fallen)
}

/// Whether the meter would look different showing `now` rather than `before`: it's
/// drawn in steps of half a decibel, a few pixels wide.
pub fn visibly_changed(before: f32, now: f32) -> bool {
    let step = |db: f32| (db * 2.0).round();
    step(before) != step(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn a_peak_is_in_dbfs_and_silence_is_the_floor() {
        assert!(close(db(peak(&[0.1, -0.5, 0.25])), -6.02), "half scale");
        assert!(close(db(peak(&[1.0])), 0.0));
        assert_eq!(peak(&[-1.5]), 1.0, "clipped");
        assert_eq!(db(peak(&[0.0, 0.0])), FLOOR_DB);
        assert_eq!(db(peak(&[])), FLOOR_DB);
        assert_eq!(db(0.000_01), FLOOR_DB, "below the floor");
        assert_eq!(db(2.0), 0.0, "never above full scale");
    }

    #[test]
    fn the_meter_is_even_in_decibels() {
        assert_eq!(fraction(FLOOR_DB), 0.0);
        assert_eq!(fraction(-30.0), 0.5);
        assert_eq!(fraction(0.0), 1.0);
        assert_eq!(fraction(-90.0), 0.0);
    }

    #[test]
    fn a_point_on_the_meter_is_a_whole_db_threshold_within_range() {
        assert_eq!(threshold_at(0.5), -30);
        assert_eq!(threshold_at(0.0), THRESHOLD_MIN_DB);
        assert_eq!(threshold_at(1.0), THRESHOLD_MAX_DB);
        assert_eq!(threshold_at(-0.2), THRESHOLD_MIN_DB, "dragged past the end");
        assert_eq!(threshold_at(1.3), THRESHOLD_MAX_DB);
        for db in THRESHOLD_MIN_DB..=THRESHOLD_MAX_DB {
            assert_eq!(
                threshold_at(fraction(f32::from(db))),
                db,
                "{db} back and forth"
            );
        }
    }

    #[test]
    fn the_meter_jumps_up_and_falls_slowly() {
        assert_eq!(falling(-50.0, -10.0, Duration::from_millis(50)), -10.0);
        assert!(close(
            falling(-10.0, FLOOR_DB, Duration::from_millis(100)),
            -13.0
        ));
        assert_eq!(
            falling(-55.0, FLOOR_DB, Duration::from_secs(1)),
            FLOOR_DB,
            "not below the floor"
        );
    }

    #[test]
    fn the_meter_redraws_only_for_a_visible_change() {
        assert!(!visibly_changed(FLOOR_DB, FLOOR_DB), "silence stays still");
        assert!(!visibly_changed(-20.0, -20.1));
        assert!(visibly_changed(-20.0, -20.6));
        assert!(visibly_changed(-20.0, -10.0));
    }
}
