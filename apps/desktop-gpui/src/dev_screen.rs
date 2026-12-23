//! The test screen, for dev builds only: with `YAPP_TEST_SCREEN` set, quick capture gets
//! drawn pictures of the displays, and sharing offers drawn screens and a window
//! ([`TestScreens`]) instead of this machine's own, so both can be walked without showing
//! anybody what is really there or asking for a permission. Release builds don't read it.
//!
//! - `YAPP_TEST_SCREEN=1`: it works.
//! - `YAPP_TEST_SCREEN=denied`: the system refuses the screen (no permission).
//! - `YAPP_TEST_SCREEN=fails`: no picture comes, and no share starts.

use std::sync::Arc;

use yapp_media_livekit::capture::still::{StillSource, TestStills};
use yapp_media_livekit::capture::{CaptureError, ScreenSource, TestScreens};

/// The variable that turns the test screen on.
pub(crate) const VAR: &str = "YAPP_TEST_SCREEN";

/// How the test screen behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Works,
    Denied,
    Fails,
}

/// The test screen `value` (of [`VAR`]) asks for: `None` for this machine's own.
pub(crate) fn mode(value: Option<&str>) -> Result<Option<Mode>, String> {
    match value.map(str::trim) {
        None | Some("" | "0") => Ok(None),
        Some("1") => Ok(Some(Mode::Works)),
        Some("denied") => Ok(Some(Mode::Denied)),
        Some("fails") => Ok(Some(Mode::Fails)),
        Some(other) => Err(format!(
            "{VAR}={other:?}: use 1, denied or fails (or leave it unset)"
        )),
    }
}

impl Mode {
    fn error(self) -> Option<CaptureError> {
        match self {
            Mode::Works => None,
            Mode::Denied => Some(CaptureError::NotPermitted),
            Mode::Fails => Some(CaptureError::Failed("the screen went away (a test)".into())),
        }
    }

    /// What quick capture sees.
    pub(crate) fn stills(self) -> Arc<dyn StillSource> {
        let source = TestStills::default();
        source.permit(self != Mode::Denied);
        source.fail_with(self.error());
        Arc::new(source)
    }

    /// What there is to share.
    pub(crate) fn screens(self) -> Arc<dyn ScreenSource> {
        Arc::new(match self.error() {
            None => TestScreens::default(),
            Some(error) => TestScreens::failing(error),
        })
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
        assert!(mode(Some("yes")).unwrap_err().contains("denied"));
    }

    #[test]
    fn quick_capture_behaves_as_each_value_says() {
        let of = yapp_media_livekit::capture::still::StillOf {
            display: 1,
            width: 4.0,
            height: 3.0,
        };
        assert!(Mode::Works.stills().permitted());
        assert_eq!(
            Mode::Works.stills().stills(&[of], &[]).map(|s| s.len()),
            Ok(1)
        );
        assert!(!Mode::Denied.stills().permitted());
        assert!(Mode::Fails.stills().permitted());
        assert!(Mode::Fails.stills().stills(&[], &[]).is_err());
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
                let opened = screens.open(source.target, &|| true).err();
                assert_eq!(opened, mode.error(), "{mode:?}");
            }
            assert!(screens.open(ShareTarget::SystemPicker, &|| true).is_err());
        }
    }
}
