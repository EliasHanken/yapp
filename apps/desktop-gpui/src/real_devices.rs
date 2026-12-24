//! The one place that says whether this run may touch this computer's microphone, speakers
//! and cameras: open them, list them, or ask the system for them.
//!
//! A debug build started to try something without devices touches none of them, whichever
//! variable asked for that; made-up ones stand in. Everything that would open one goes by
//! this:
//! - calls, and all they list and preview: the engine (`bridge.rs`);
//! - Settings › Voice (its meter, "Test my mic" and what that plays) and voice messages:
//!   [`crate::mic_test::streams`];
//! - whether voice messages may have the microphone: `voice_message/devices.rs`;
//! - the app's own sounds: `sounds/output.rs`.
//!
//! Tests never touch any, and a release reads no variable: it always may.

/// Whether this run may.
#[cfg(any(test, not(debug_assertions)))]
pub(crate) fn allowed() -> bool {
    !cfg!(test)
}

/// Whether this run may.
#[cfg(all(debug_assertions, not(test)))]
pub(crate) fn allowed() -> bool {
    static ALLOWED: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| allowed_by(|name| std::env::var(name).ok()));
    *ALLOWED
}

/// Whether a run with these variables may. One that can't be read counts as asked for: a
/// typing error must not open the real thing.
#[cfg(debug_assertions)]
pub(crate) fn allowed_by(var: impl Fn(&str) -> Option<String>) -> bool {
    use crate::mic_test::pretend::{self, Pretend};
    use crate::{dev_camera, dev_screen};

    let camera = dev_camera::mode(var(dev_camera::VAR).as_deref()) != Ok(None);
    let screen = dev_screen::mode(var(dev_screen::VAR).as_deref()) != Ok(None);
    let quiet = var("YAPP_SOUNDS").as_deref() == Some("off");
    let microphone = var(pretend::VAR).is_some_and(|value| Pretend::named(&value).is_some());
    // There are no calls in a fixture, so nothing real is there to be tried.
    let fixture = var("YAPP_FIXTURE").is_some();
    !(camera || microphone || fixture || screen && quiet)
}

#[cfg(test)]
mod tests {
    #[test]
    fn tests_may_not() {
        assert!(!super::allowed());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_run_that_asks_for_anything_made_up_in_calls_touches_no_real_device() {
        let allowed = |set: &[(&str, &str)]| {
            super::allowed_by(|name| {
                let found = set.iter().find(|(n, _)| *n == name);
                found.map(|(_, value)| (*value).to_owned())
            })
        };
        assert!(allowed(&[]));
        assert!(allowed(&[
            ("YAPP_TEST_CAMERA", "0"),
            ("YAPP_TEST_MICROPHONE", ""),
            ("YAPP_TEST_SCREEN", "1"),
        ]));
        assert!(allowed(&[("YAPP_SOUNDS", "off")]), "calls are heard");
        for asked in [
            &[("YAPP_TEST_CAMERA", "1")][..],
            &[("YAPP_TEST_CAMERA", "denied")],
            &[("YAPP_TEST_CAMERA", "a typing error")],
            &[("YAPP_TEST_MICROPHONE", "1")],
            &[("YAPP_TEST_MICROPHONE", "a typing error")],
            &[("YAPP_TEST_SCREEN", "1"), ("YAPP_SOUNDS", "off")],
            &[("YAPP_FIXTURE", "cache.sqlite3")],
        ] {
            assert!(!allowed(asked), "{asked:?}");
        }
    }
}
