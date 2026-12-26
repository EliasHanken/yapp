//! Where the walls round a game have held (ADR-0021, "When a system gets games"). A web view
//! changes without us, so our server says in which ones an attack run let nothing out
//! (deployment/hetzner/box/games-word.py), and which systems are turned off by hand.
//!
//! This word can only take games away. Which systems can have them is built into the app.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::link::End;

/// Which walls these are. What held for one number says nothing of the next, so it goes up by
/// one with every change to a wall. A test in apps/game-window sees when their files change,
/// and .github/workflows/game-window-views.yml reads it from this line.
pub const WALLS: u32 = 2;

/// The oldest WebView2 a game opens in, whatever a word says: the first one the walls were tried
/// on. An older one may not know them all. It brings itself up to date, as a browser does.
/// The trial reads it from this line, and there tries only that no game opens.
pub const OLDEST_WEBVIEW: u32 = 158;

/// Whether a game may open in the WebView2 of this `version`, if the walls have `held` in those.
pub fn fits(version: &str, held: &[u32]) -> Result<(), End> {
    let first = version.split('.').next().and_then(|n| n.parse().ok());
    match first {
        Some(first) if first >= OLDEST_WEBVIEW => match held.contains(&first) {
            true => Ok(()),
            false => Err(End::Untried),
        },
        _ => Err(End::OldWebView),
    }
}

/// How long a word counts. The server says a new one every hour.
const FRESH: u64 = 7 * 24 * 60 * 60;
/// How far ahead of this computer's clock a word may be.
const AHEAD: u64 = 24 * 60 * 60;
/// The longest word read.
pub const LONGEST: usize = 16 * 1024;

/// A system a word can turn off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Macos,
    Windows,
}

/// The word, as our server says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Word {
    v: u32,
    /// Seconds since 1970.
    made: u64,
    /// Every system that's turned off.
    off: Vec<String>,
    /// For each number of [`WALLS`], the web views they held in: the first number of each.
    windows: BTreeMap<u32, Vec<u32>>,
}

impl Word {
    pub fn read(text: &[u8]) -> Option<Word> {
        let word: Word = serde_json::from_slice(text).ok()?;
        (word.v == 1).then_some(word)
    }

    /// What's left of this word after an answer nobody could read: what it turned off stays off,
    /// and no web view holds any more.
    pub fn only_off(mut self) -> Word {
        self.windows.clear();
        self
    }

    /// Whether `system` is turned off by hand. That counts however old the word is.
    pub fn is_off(&self, system: System) -> bool {
        let name = match system {
            System::Macos => "macos",
            System::Windows => "windows",
        };
        self.off.iter().any(|off| off == name)
    }

    /// The web views on Windows these walls have held in, as far as this word still counts at
    /// `now`, in seconds since 1970. None is the answer to every doubt.
    pub fn held(&self, now: Duration) -> &[u32] {
        let now = now.as_secs();
        let counts =
            self.made <= now.saturating_add(AHEAD) && now.saturating_sub(self.made) <= FRESH;
        match self.windows.get(&WALLS) {
            Some(held) if counts && !self.is_off(System::Windows) => held,
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MADE: u64 = 1_800_000_000;

    fn word(off: &str, windows: &str) -> Word {
        let text = format!(r#"{{"v":1,"made":{MADE},"off":[{off}],"windows":{{{windows}}}}}"#);
        Word::read(text.as_bytes()).unwrap()
    }

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn only_these_walls_count() {
        let mine = word("", &format!(r#""{WALLS}":[158,159],"{}":[160]"#, WALLS + 1));
        assert_eq!(mine.held(at(MADE)), [158, 159]);
        let others = word("", &format!(r#""{}":[160]"#, WALLS + 1));
        assert!(others.held(at(MADE)).is_empty());
    }

    #[test]
    fn a_word_counts_for_a_week() {
        let word = word("", &format!(r#""{WALLS}":[159]"#));
        assert_eq!(word.held(at(MADE + FRESH)), [159]);
        assert!(word.held(at(MADE + FRESH + 1)).is_empty());
        // A clock that's a little behind is fine, one that's years behind isn't.
        assert_eq!(word.held(at(MADE - AHEAD)), [159]);
        assert!(word.held(at(MADE - AHEAD - 1)).is_empty());
        assert!(word.held(Duration::ZERO).is_empty());
    }

    #[test]
    fn off_wins_and_stays_however_old_it_is() {
        let word = word(r#""windows""#, &format!(r#""{WALLS}":[159]"#));
        assert!(word.held(at(MADE)).is_empty());
        assert!(word.is_off(System::Windows) && !word.is_off(System::Macos));
    }

    #[test]
    fn a_game_opens_only_where_the_walls_held() {
        let held = [131, 158, 159];
        assert_eq!(fits("159.0.4402.78", &held), Ok(()));
        assert_eq!(fits("160.0.1.1", &held), Err(End::Untried));
        assert_eq!(fits("159.0.4402.78", &[]), Err(End::Untried));
    }

    #[test]
    fn one_older_than_the_oldest_is_refused_whatever_the_word_says() {
        assert_eq!(fits("131.0.2903.86", &[131]), Err(End::OldWebView));
        assert_eq!(fits("", &[0]), Err(End::OldWebView));
        assert_eq!(fits("new", &[158]), Err(End::OldWebView));
    }

    #[test]
    fn what_isnt_a_word_is_none() {
        for odd in [
            "",
            "{}",
            "<html>",
            r#"{"v":2,"made":1,"off":[],"windows":{}}"#,
            r#"{"v":1,"made":-1,"off":[],"windows":{}}"#,
            r#"{"v":1,"made":1,"off":"windows","windows":{}}"#,
            r#"{"v":1,"made":1,"windows":{}}"#,
            r#"{"v":1,"made":1,"off":[],"windows":{"one":[159]}}"#,
            r#"{"v":1,"made":1,"off":[],"windows":{"1":["159"]}}"#,
        ] {
            assert_eq!(Word::read(odd.as_bytes()), None, "{odd}");
        }
    }
}
