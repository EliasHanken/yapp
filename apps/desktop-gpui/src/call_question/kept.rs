//! Whether this device asks how a call was, and when it last did: a small file in the
//! app's data folder, for the device rather than an account. An account's own settings go
//! as it signs out, and a question turned off for good must stay off.

use std::io;
use std::path::{Path, PathBuf};

use gpui::Global;
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

const FILE: &str = "call-question.json";

/// How long it's quiet after asking, answered or not.
pub(crate) const BETWEEN: Duration = Duration::days(7);

/// The file. Without it as a global (a test, or the app without a data folder) nothing asks.
pub(crate) struct Kept {
    file: PathBuf,
}

impl Global for Kept {}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// You turned it off.
    off: bool,
    /// When it last asked, in seconds since 1970.
    asked_at: Option<i64>,
}

impl Kept {
    pub(crate) fn in_dir(dir: &Path) -> Kept {
        Kept {
            file: dir.join(FILE),
        }
    }

    /// What's kept; nothing yet reads as the defaults, and a file that can't be read as off:
    /// it may have said so.
    fn read(&self) -> State {
        let off = State {
            off: true,
            asked_at: None,
        };
        match std::fs::read(&self.file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(off),
            Err(e) if e.kind() == io::ErrorKind::NotFound => State::default(),
            Err(_) => off,
        }
    }

    /// Written whole beside it first, so that a crash can't leave half a file.
    fn write(&self, state: &State) -> io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let new = self.file.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(state)?)?;
        std::fs::rename(&new, &self.file)
    }

    /// Whether it may ask at all: yes until you turn it off.
    pub(crate) fn asks(&self) -> bool {
        !self.read().off
    }

    pub(crate) fn set_asks(&self, asks: bool) -> io::Result<()> {
        self.write(&State {
            off: !asks,
            ..self.read()
        })
    }

    /// Whether to ask now, noting it as asked if so. If that can't be noted it doesn't ask:
    /// it would after every call.
    pub(crate) fn take_turn(&self, now: OffsetDateTime) -> bool {
        let state = self.read();
        // A clock that was set back counts as the time that seems to be left.
        let quiet = |at: i64| (now.unix_timestamp() - at).abs() < BETWEEN.whole_seconds();
        if state.off || state.asked_at.is_some_and(quiet) {
            return false;
        }
        let asked = self.write(&State {
            asked_at: Some(now.unix_timestamp()),
            ..state
        });
        if let Err(e) = &asked {
            log::warn!("noting that a call was asked about: {e}");
        }
        asked.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: OffsetDateTime = time::macros::datetime!(2026-12-27 20:00 UTC);

    #[test]
    fn it_asks_once_a_week_at_most() {
        let dir = tempfile::tempdir().expect("a folder");
        let kept = || Kept::in_dir(dir.path());
        assert!(kept().take_turn(NOW));
        assert!(!kept().take_turn(NOW), "also after a restart");
        assert!(!kept().take_turn(NOW + BETWEEN - Duration::minutes(1)));
        assert!(kept().take_turn(NOW + BETWEEN));
    }

    #[test]
    fn turned_off_it_stays_off_until_you_turn_it_on() {
        let dir = tempfile::tempdir().expect("a folder");
        let kept = || Kept::in_dir(dir.path());
        assert!(kept().asks());
        kept().set_asks(false).expect("saved");
        assert!(!kept().asks());
        assert!(!kept().take_turn(NOW + Duration::days(3650)));
        kept().set_asks(true).expect("saved");
        assert!(kept().take_turn(NOW));
    }

    #[test]
    fn a_file_nobody_can_read_counts_as_off() {
        let dir = tempfile::tempdir().expect("a folder");
        std::fs::write(dir.path().join(FILE), "{ half").expect("written");
        assert!(!Kept::in_dir(dir.path()).take_turn(NOW));
    }

    #[test]
    fn what_cant_be_noted_isnt_asked() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("not-a-folder");
        std::fs::write(&file, "").expect("written");
        assert!(!Kept::in_dir(&file).take_turn(NOW));
    }
}
