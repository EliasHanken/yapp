//! A made-up update, for dev builds only: with `YAPP_TEST_UPDATE` set, the app says a new
//! version waits, so its notice, the dot and Settings › About and updates can be walked.
//! Nothing is asked of an update server, and nothing is downloaded or restarted: Restart
//! says it couldn't. Release builds don't read it.
//!
//! - `YAPP_TEST_UPDATE=ready`: one is ready to restart into.
//! - `YAPP_TEST_UPDATE=download`: one has to be downloaded by hand.

use yapp_client_core::updater::{ManualWhy, UpdateStatus, Version};

/// The variable that turns it on.
pub(crate) const VAR: &str = "YAPP_TEST_UPDATE";

/// Newer than any real one.
const MADE_UP: Version = Version::new(99, 0, 0);

/// The state `value` (of [`VAR`]) asks for: `None` for the real updater.
pub(crate) fn status(value: Option<&str>) -> Result<Option<UpdateStatus>, String> {
    match value.map(str::trim) {
        None | Some("" | "0") => Ok(None),
        Some("1" | "ready") => Ok(Some(UpdateStatus::ReadyToRestart(MADE_UP))),
        Some("download") => Ok(Some(UpdateStatus::Manual {
            version: MADE_UP,
            why: ManualWhy::TooOld,
        })),
        Some(other) => Err(format!(
            "{VAR}={other:?}: use ready or download (or leave it unset)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_word_makes_one_up() {
        for off in [None, Some(""), Some("0")] {
            assert_eq!(status(off), Ok(None));
        }
        let ready = UpdateStatus::ReadyToRestart(MADE_UP);
        assert_eq!(status(Some("ready")), Ok(Some(ready)));
        let by_hand = status(Some("download")).expect("known");
        assert!(matches!(by_hand, Some(UpdateStatus::Manual { .. })));
        assert!(status(Some("yes please")).is_err());
    }
}
