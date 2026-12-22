//! Trying quick capture on screen without the permission: `YAPP_TEST_SCREEN` puts drawn
//! pictures in place of the displays' own (docs/running.md). Debug builds only.

use std::sync::Arc;

use yapp_media_livekit::capture::CaptureError;
use yapp_media_livekit::capture::still::{StillSource, TestStills};

/// The variable that asks for it.
pub(crate) const VAR: &str = "YAPP_TEST_SCREEN";

/// The test pictures `value` (of [`VAR`]) asks for: `None` for the real displays.
pub(crate) fn stills(value: Option<&str>) -> Result<Option<Arc<dyn StillSource>>, String> {
    let source = TestStills::default();
    match value.map(str::trim) {
        None | Some("" | "0") => return Ok(None),
        Some("1") => {}
        Some("denied") => source.permit(false),
        Some("fails") => source.fail_with(Some(CaptureError::Failed(
            "the screen went away (a test)".into(),
        ))),
        Some(other) => {
            return Err(format!(
                "{VAR}={other:?}: use 1, denied or fails (or leave it unset)"
            ));
        }
    }
    Ok(Some(Arc::new(source)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_empty_or_zero_is_the_real_screen_and_anything_unknown_is_an_error() {
        for value in [None, Some(""), Some("0")] {
            assert!(stills(value).unwrap().is_none(), "{value:?}");
        }
        assert!(stills(Some("yes")).unwrap_err().contains("denied"));
    }

    #[test]
    fn each_value_behaves_as_it_says() {
        let source = |value| stills(Some(value)).unwrap().unwrap();
        assert!(source("1").permitted());
        let of = yapp_media_livekit::capture::still::StillOf {
            display: 1,
            width: 4.0,
            height: 3.0,
        };
        assert_eq!(source("1").stills(&[of], &[]).map(|s| s.len()), Ok(1));
        assert!(!source("denied").permitted());
        assert!(source("fails").permitted());
        assert!(source("fails").stills(&[], &[]).is_err());
    }
}
