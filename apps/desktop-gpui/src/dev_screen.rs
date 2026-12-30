//! The test screen, for dev builds only: with `YAPP_TEST_SCREEN` set, quick capture gets
//! drawn pictures of the displays, and sharing offers drawn screens and a window
//! ([`TestScreens`]) instead of this machine's own, so both can be walked without showing
//! anybody what is really there or asking for a permission. Release builds don't read it.
//!
//! What's drawn has a quiet tone for its sound, sent once whoever shares turns it on. With
//! `YAPP_SOUNDS=off` too, calls open no microphone or speakers. A copy that only listens
//! needs just that one to never play it aloud: what would have been played is written to
//! stderr instead ([`meter`]).
//!
//! - `YAPP_TEST_SCREEN=1`: it works.
//! - `YAPP_TEST_SCREEN=denied`: the system refuses the screen (no permission).
//! - `YAPP_TEST_SCREEN=fails`: no picture comes, and no share starts.
//! - `YAPP_TEST_SCREEN=real`: this machine's own after all, for somebody to try by hand in
//!   calls that open no microphone or speakers (with `YAPP_SOUNDS=off`, or the test camera).

use std::sync::{Arc, Mutex};

use yapp_media_livekit::capture::still::{StillSource, TestStills};
use yapp_media_livekit::capture::{CaptureError, ScreenSource, TestScreens, platform};
use yapp_media_livekit::{Hear, SAMPLE_RATE};

/// The variable that turns the test screen on.
pub(crate) const VAR: &str = "YAPP_TEST_SCREEN";

/// How the test screen behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Works,
    Denied,
    Fails,
    /// Not drawn: this machine's own.
    Real,
}

/// The test screen `value` (of [`VAR`]) asks for: `None` for this machine's own.
pub(crate) fn mode(value: Option<&str>) -> Result<Option<Mode>, String> {
    match value.map(str::trim) {
        None | Some("" | "0") => Ok(None),
        Some("1") => Ok(Some(Mode::Works)),
        Some("denied") => Ok(Some(Mode::Denied)),
        Some("fails") => Ok(Some(Mode::Fails)),
        Some("real") => Ok(Some(Mode::Real)),
        Some(other) => Err(format!(
            "{VAR}={other:?}: use 1, denied, fails or real (or leave it unset)"
        )),
    }
}

impl Mode {
    fn error(self) -> Option<CaptureError> {
        match self {
            Mode::Works | Mode::Real => None,
            Mode::Denied => Some(CaptureError::NotPermitted),
            Mode::Fails => Some(CaptureError::Failed("the screen went away (a test)".into())),
        }
    }

    /// What quick capture sees; `None` for this machine's own.
    pub(crate) fn stills(self) -> Option<Arc<dyn StillSource>> {
        if self == Mode::Real {
            return None;
        }
        let source = TestStills::default();
        source.permit(self != Mode::Denied);
        source.fail_with(self.error());
        Some(Arc::new(source))
    }

    /// What there is to share.
    pub(crate) fn screens(self) -> Arc<dyn ScreenSource> {
        if self == Mode::Real {
            return platform();
        }
        Arc::new(match self.error() {
            None => TestScreens::default(),
            Some(error) => TestScreens::failing(error),
        })
    }
}

/// Writes how the shares you hear sound, as each changes: the pitch and how loud, at your
/// volume, once a second at most.
pub(crate) fn meter() -> Hear {
    let heard = Mutex::new(Heard::default());
    Arc::new(move |_, samples| {
        let mut heard = heard.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(line) = heard.add(samples) {
            eprintln!("yapp-gpui: share sound: {line}");
        }
    })
}

/// What was heard this second. For one share at a time, as a walk has.
#[derive(Default)]
struct Heard {
    samples: u32,
    crossings: u32,
    loudest: u16,
    below: bool,
    /// What was said last.
    said: String,
}

impl Heard {
    /// The line to write now, if a second is over and sounded different from the last.
    fn add(&mut self, samples: &[i16]) -> Option<String> {
        for sample in samples {
            self.samples += 1;
            self.loudest = self.loudest.max(sample.unsigned_abs());
            let below = *sample < 0;
            self.crossings += u32::from(below != self.below);
            self.below = below;
        }
        if self.samples < SAMPLE_RATE {
            return None;
        }
        let percent = f64::from(self.loudest) * 100.0 / f64::from(i16::MAX);
        let line = match self.loudest {
            0 => "silent".to_owned(),
            // To the nearest ten, so that a steady tone is said once.
            _ => format!(
                "about {} Hz at {percent:.0} %",
                (self.crossings / 2 + 5) / 10 * 10
            ),
        };
        *self = Heard {
            below: self.below,
            said: std::mem::take(&mut self.said),
            ..Heard::default()
        };
        if line == self.said {
            return None;
        }
        self.said.clone_from(&line);
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::{SharePicking, ShareTarget};

    use super::*;

    #[test]
    fn unset_empty_or_zero_is_the_real_screen_and_anything_unknown_is_an_error() {
        for value in [None, Some(""), Some("0")] {
            assert_eq!(mode(value), Ok(None), "{value:?}");
        }
        assert_eq!(mode(Some("1")), Ok(Some(Mode::Works)));
        assert_eq!(mode(Some("denied")), Ok(Some(Mode::Denied)));
        assert_eq!(mode(Some("fails")), Ok(Some(Mode::Fails)));
        assert_eq!(mode(Some("real")), Ok(Some(Mode::Real)));
        assert!(mode(Some("yes")).unwrap_err().contains("denied"));
    }

    #[test]
    fn quick_capture_behaves_as_each_value_says() {
        let of = yapp_media_livekit::capture::still::StillOf {
            display: 1,
            width: 4.0,
            height: 3.0,
        };
        let drawn = |mode: Mode| mode.stills().expect("drawn");
        assert!(drawn(Mode::Works).permitted());
        let stills = drawn(Mode::Works).stills(&[of], &[]);
        assert_eq!(stills.map(|s| s.len()), Ok(1));
        assert!(!drawn(Mode::Denied).permitted());
        assert!(drawn(Mode::Fails).permitted());
        assert!(drawn(Mode::Fails).stills(&[], &[]).is_err());
        assert!(Mode::Real.stills().is_none(), "this machine's own");
    }

    #[test]
    fn the_meter_says_a_tone_once_and_then_that_its_silent() {
        let tone = yapp_media_livekit::Headless::tone(330.0);
        let mut heard = Heard::default();
        let mut second = |loud: bool| -> Vec<String> {
            let frame = |n| {
                let mut samples = [0; 480];
                if loud {
                    tone(n, &mut samples);
                }
                heard.add(&samples)
            };
            (0..100).filter_map(frame).collect()
        };
        assert_eq!(second(true), ["about 330 Hz at 24 %"]);
        assert!(second(true).is_empty());
        assert_eq!(second(false), ["silent"]);
        assert!(second(false).is_empty());
    }

    /// Whatever the value, the list is the app's own, of drawn ones: the system's picker
    /// would offer the real screen.
    #[test]
    fn sharing_offers_only_the_drawn_screens_and_does_as_each_value_says() {
        for mode in [Mode::Works, Mode::Denied, Mode::Fails] {
            let screens = mode.screens();
            assert_eq!(screens.support().picking, SharePicking::List);
            for source in screens.sources().unwrap() {
                assert!(source.title.starts_with("Test "), "{}", source.title);
                let opened = screens.open(source.target, true, &|| true).err();
                assert_eq!(opened, mode.error(), "{mode:?}");
            }
            assert!(
                screens
                    .open(ShareTarget::SystemPicker, true, &|| true)
                    .is_err()
            );
        }
    }
}
