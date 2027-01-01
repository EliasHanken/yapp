//! What's new (beta slice 9): after an update, a calm sheet with that version's notes,
//! once per version. The notes are bundled in the app (`assets/whats-new/<version>.md`,
//! compiled in, never fetched). Which version this device last showed is a small file
//! in the app's data folder, for the device rather than an account: the app updates
//! once for everyone signed in on it. A first install has nothing new to tell: at
//! launch, before signing in fills the data folder, an empty one notes the version
//! ([`at_launch`]). With nothing noted, the app was used before this file existed, and
//! counts as updated. Settings › About and updates opens the sheet again. How the notes are read
//! is [`notes`]; the sheet is [`sheet`].

pub(crate) mod notes;
pub(crate) mod sheet;

use std::path::{Path, PathBuf};

use gpui::{AppContext as _, Context, Window};

use crate::shell::{ModalKind, Shell};
use sheet::{GotIt, WhatsNewSheet};

/// Every version's notes, as written: the version, then its Markdown. A new release
/// adds its file and a line here (a test checks that none is left out).
const NOTES: &[(&str, &str)] = &[
    ("0.0.1", include_str!("../assets/whats-new/0.0.1.md")),
    ("0.0.2", include_str!("../assets/whats-new/0.0.2.md")),
    ("0.0.3", include_str!("../assets/whats-new/0.0.3.md")),
    ("0.0.4", include_str!("../assets/whats-new/0.0.4.md")),
    ("0.0.5", include_str!("../assets/whats-new/0.0.5.md")),
    ("0.0.6", include_str!("../assets/whats-new/0.0.6.md")),
    ("0.0.7", include_str!("../assets/whats-new/0.0.7.md")),
    ("0.0.8", include_str!("../assets/whats-new/0.0.8.md")),
    ("0.0.9", include_str!("../assets/whats-new/0.0.9.md")),
    ("0.0.10", include_str!("../assets/whats-new/0.0.10.md")),
    ("0.0.11", include_str!("../assets/whats-new/0.0.11.md")),
    ("0.0.12", include_str!("../assets/whats-new/0.0.12.md")),
    ("0.0.13", include_str!("../assets/whats-new/0.0.13.md")),
    ("0.0.14", include_str!("../assets/whats-new/0.0.14.md")),
    ("0.0.15", include_str!("../assets/whats-new/0.0.15.md")),
    ("0.0.16", include_str!("../assets/whats-new/0.0.16.md")),
];

/// This build's version.
pub(crate) const THIS_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The notes for `version`, if it has any.
pub(crate) fn notes_for(version: &str) -> Option<&'static str> {
    NOTES
        .iter()
        .find(|(v, _)| *v == version)
        .map(|(_, text)| *text)
}

/// The name of the file that keeps the version last shown, in the data folder.
const SEEN_FILE: &str = "whats-new-seen";

/// Which version's notes this device last showed, kept in `dir`.
pub(crate) struct Seen {
    file: PathBuf,
}

impl Seen {
    pub(crate) fn in_dir(dir: &Path) -> Seen {
        Seen {
            file: dir.join(SEEN_FILE),
        }
    }

    fn read(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.file).ok()?;
        Some(text.trim().to_owned()).filter(|v| !v.is_empty())
    }

    /// Note `version` as shown. Best effort: if it can't be written, the sheet shows
    /// again next start, which is better than never.
    fn mark(&self, version: &str) {
        if let Some(dir) = self.file.parent()
            && let Err(e) =
                std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&self.file, version))
        {
            log::warn!("noting What's new as seen: {e}");
        }
    }

    /// At launch, before signing in writes anything: an empty data folder
    /// (`used_before` false) is a first install, with nothing new to tell, so it notes
    /// `version` as shown.
    fn at_launch(&self, version: &str, used_before: bool) {
        if !used_before && self.read().is_none() {
            self.mark(version);
        }
    }

    /// Whether to show `version`'s notes now, noting them as shown if so: only if it
    /// `has_notes` and this device last showed an older version, or noted none (the
    /// app was used before What's new existed; a first install noted its version at
    /// launch).
    pub(crate) fn take_due(&self, version: &str, has_notes: bool) -> bool {
        let due = has_notes && self.read().is_none_or(|seen| is_older(&seen, version));
        if due {
            self.mark(version);
        }
        due
    }
}

/// Whether version `a` is older than `b` (`major.minor.patch`; anything after a `-` or
/// `+` is ignored). One that can't be read is taken as older, so the notes show.
fn is_older(a: &str, b: &str) -> bool {
    match (numbers(a), numbers(b)) {
        (Some(a), Some(b)) => a < b,
        _ => a != b,
    }
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let n = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(n)
}

/// At launch, before signing in: note a first install in the data folder `dir`, so it
/// isn't told what's new.
pub(crate) fn at_launch(dir: &Path) {
    Seen::in_dir(dir).at_launch(THIS_VERSION, used_before(dir));
}

/// Whether the data folder `dir` already held the app's data: then this start is an
/// update, not a first install.
fn used_before(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .is_ok_and(|mut entries| entries.any(|e| e.is_ok_and(|e| e.file_name() != SEEN_FILE)))
}

impl Shell {
    /// At start: this version's notes, if this device hasn't shown them yet.
    pub(crate) fn whats_new_at_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = match crate::bridge::data_dir() {
            Ok(dir) => dir,
            Err(e) => return log::warn!("What's new: {e}"),
        };
        let has_notes = notes_for(THIS_VERSION).is_some();
        if Seen::in_dir(&dir).take_due(THIS_VERSION, has_notes) {
            self.open_whats_new(window, cx);
        }
    }

    /// This version's notes in their sheet (from start, or Settings › About and updates).
    pub(crate) fn open_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(notes) = notes_for(THIS_VERSION) else {
            return;
        };
        let theme = self.theme;
        let sheet = cx.new(|cx| WhatsNewSheet::new(theme, THIS_VERSION, notes, cx));
        let sub = cx.subscribe_in(&sheet, window, |this, _, _: &GotIt, window, cx| {
            this.close_modal(window, cx)
        });
        self.open_modal(ModalKind::WhatsNew, sheet, sub, window, cx);
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_new_shows_once_per_version() {
        let dir = tempfile::tempdir().unwrap();
        let seen = Seen::in_dir(dir.path());
        // A first install has nothing new to tell, even once signing in has made the
        // cache: launch noted its version first.
        seen.at_launch("0.0.1", used_before(dir.path()));
        std::fs::write(dir.path().join("cache.sqlite3"), "").unwrap();
        assert!(!seen.take_due("0.0.1", true));
        // Updated: shown once, at the first start of the new version.
        seen.at_launch("0.0.2", used_before(dir.path()));
        assert!(seen.take_due("0.0.2", true));
        assert!(!seen.take_due("0.0.2", true), "once");
        // A version without notes shows nothing; nor does going back to an older one.
        assert!(!seen.take_due("0.0.3", false));
        assert!(!seen.take_due("0.0.1", true));
        // The next one with notes shows, once.
        assert!(seen.take_due("0.1.0", true));
        assert!(!seen.take_due("0.1.0", true));
    }

    #[test]
    fn an_app_used_before_whats_new_existed_counts_as_updated() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!used_before(dir.path()), "empty: a first install");
        assert!(!used_before(&dir.path().join("missing")));
        std::fs::write(dir.path().join("cache.sqlite3"), "").unwrap();
        assert!(used_before(dir.path()));
        let seen = Seen::in_dir(dir.path());
        seen.at_launch("0.0.2", true);
        assert!(seen.take_due("0.0.2", true));
    }

    #[test]
    fn versions_compare_by_their_numbers() {
        assert!(is_older("0.0.9", "0.0.10"));
        assert!(is_older("0.9.0", "1.0.0"));
        assert!(!is_older("1.0.0", "1.0.0-beta.1"), "the same numbers");
        assert!(!is_older("0.2.0", "0.1.9"));
        assert!(is_older("garbage", "0.1.0"), "unreadable: show");
    }

    #[test]
    fn every_notes_file_is_compiled_in() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/whats-new");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter_map(|name| name.strip_suffix(".md").map(str::to_owned))
            .collect();
        files.sort();
        let mut listed: Vec<String> = NOTES.iter().map(|(v, _)| (*v).to_owned()).collect();
        listed.sort();
        assert_eq!(files, listed);
        for (version, text) in NOTES {
            assert!(numbers(version).is_some(), "{version} is a version");
            assert!(!notes::blocks(text).is_empty(), "{version} says something");
        }
    }

    /// A release says what's new in it: bumping the version needs its notes.
    #[test]
    fn this_version_has_notes() {
        assert!(
            notes_for(THIS_VERSION).is_some(),
            "add assets/whats-new/{THIS_VERSION}.md"
        );
    }
}
