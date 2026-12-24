//! What a Play box game is made of: a note, and its two halves as WebAssembly components.
//!
//! ```toml
//! name = "Pong"
//! maker = "YAPP"
//! version = "1"
//! licence = "MIT"
//! by_keyboard = true
//! play = "0.1"       # the version of wit/play.wit it was made for
//! ticks = 30         # how often its rules run in a second: 0, 10, 20 or 30
//!
//! [[controls]]
//! name = "Up"
//! keys = ["up", "w"]
//! ```

use serde::Deserialize;
use yapp_domain::GameLabel;
use yapp_game_package::{Package, Rules};

use crate::picture::is_line;

/// The note. Web games have one with the same name beside their files; here it's inside.
pub const NOTE: &str = "yapp-game.toml";
pub const RULES_HALF: &str = "rules.wasm";
pub const SCREEN_HALF: &str = "screen.wasm";

/// The largest either half can be.
pub const MAX_HALF: usize = 2 * 1024 * 1024;
const MAX_NOTE: usize = 16 * 1024;
/// The version of `wit/play.wit` a game is made for.
pub const PLAY: &str = "0.1";
pub const MAX_CONTROLS: usize = 16;
const MAX_KEYS: usize = 4;
const MAX_CONTROL_NAME: usize = 20;
const TICKS: [u8; 4] = [0, 10, 20, 30];

/// A Play box game's package. Pictures and sounds come with a later version.
pub const RULES: Rules = Rules {
    start: NOTE,
    max_bytes: 16 * 1024 * 1024,
    max_files: 8,
    takes: |name| {
        [
            NOTE,
            RULES_HALF,
            SCREEN_HALF,
            "LICENSE",
            "LICENCE",
            "COPYING",
        ]
        .contains(&name)
    },
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Package(#[from] yapp_game_package::Error),
    #[error("it has no {0}")]
    Missing(&'static str),
    #[error("{0} is larger than a game's half can be")]
    TooLarge(&'static str),
    #[error("in {NOTE}: {0}")]
    Note(String),
}

/// Something a player can do, by a name they read and the keys it starts with.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub name: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub name: GameLabel,
    pub maker: GameLabel,
    pub version: GameLabel,
    pub licence: GameLabel,
    /// Whoever approved it played it with the keyboard alone.
    #[serde(default)]
    pub by_keyboard: bool,
    pub play: String,
    pub ticks: u8,
    #[serde(default)]
    pub controls: Vec<Control>,
}

impl Note {
    pub fn read(text: &[u8]) -> Result<Note, Error> {
        let wrong = |what: &str| Error::Note(what.to_owned());
        if text.len() > MAX_NOTE {
            return Err(wrong("it's too long"));
        }
        let text = std::str::from_utf8(text).map_err(|_| wrong("it isn't text"))?;
        let note: Note = toml::from_str(text).map_err(|e| wrong(e.message()))?;
        if note.play != PLAY {
            return Err(wrong(&format!("this YAPP plays games made for {PLAY}")));
        }
        if !TICKS.contains(&note.ticks) {
            return Err(wrong("ticks is 0, 10, 20 or 30"));
        }
        if note.controls.len() > MAX_CONTROLS {
            return Err(wrong("a game has at most 16 controls"));
        }
        let mut keys: Vec<&str> = Vec::new();
        for control in &note.controls {
            let length = control.name.chars().count();
            if !(1..=MAX_CONTROL_NAME).contains(&length) || !is_line(&control.name) {
                return Err(wrong("a control's name is 1 to 20 letters"));
            }
            if !(1..=MAX_KEYS).contains(&control.keys.len()) {
                return Err(wrong("a control has 1 to 4 keys"));
            }
            for key in &control.keys {
                if !is_key(key) {
                    return Err(wrong(
                        "a key is a letter from a to z, a digit, up, down, left, right or space",
                    ));
                }
                if keys.contains(&key.as_str()) {
                    return Err(wrong("each key belongs to one control"));
                }
                keys.push(key);
            }
        }
        Ok(note)
    }

    /// The control that `key` is for.
    pub fn control(&self, key: &str) -> Option<u8> {
        let has = |control: &Control| control.keys.iter().any(|k| k == key);
        let at = self.controls.iter().position(has)?;
        u8::try_from(at).ok()
    }
}

/// The keys a game may have: none that YAPP needs to get out of it, like Esc and Tab.
fn is_key(key: &str) -> bool {
    match key.as_bytes() {
        [one] => one.is_ascii_lowercase() || one.is_ascii_digit(),
        _ => ["up", "down", "left", "right", "space"].contains(&key),
    }
}

/// A game, read out of its package. Its halves are a stranger's until the box has them.
#[derive(Debug)]
pub struct Game {
    pub note: Note,
    pub rules: Vec<u8>,
    pub screen: Vec<u8>,
}

impl Game {
    pub fn read(package: &Package) -> Result<Game, Error> {
        let note = Note::read(package.file(NOTE).ok_or(Error::Missing(NOTE))?)?;
        let half = |name: &'static str| {
            let bytes = package.file(name).ok_or(Error::Missing(name))?;
            match bytes.len() <= MAX_HALF {
                true => Ok(bytes.to_vec()),
                false => Err(Error::TooLarge(name)),
            }
        };
        Ok(Game {
            note,
            rules: half(RULES_HALF)?,
            screen: half(SCREEN_HALF)?,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const GOOD: &str = r#"
        name = "Pong"
        maker = "YAPP"
        version = "1"
        licence = "MIT"
        play = "0.1"
        ticks = 30
        [[controls]]
        name = "Up"
        keys = ["up", "w"]
        [[controls]]
        name = "Down"
        keys = ["down", "s"]
    "#;

    fn wrong(from: &str, to: &str) -> String {
        assert!(GOOD.contains(from));
        let note = Note::read(GOOD.replacen(from, to, 1).as_bytes());
        note.unwrap_err().to_string()
    }

    #[test]
    fn a_note_says_which_key_is_which_control() {
        let note = Note::read(GOOD.as_bytes()).unwrap();
        assert_eq!(note.control("w"), Some(0));
        assert_eq!(note.control("down"), Some(1));
        assert_eq!(note.control("x"), None);
    }

    #[test]
    fn a_note_that_isnt_right_is_refused_with_why() {
        assert!(wrong(r#""0.1""#, r#""0.2""#).contains("made for 0.1"));
        assert!(wrong("ticks = 30", "ticks = 60").contains("ticks is"));
        assert!(wrong(r#""Pong""#, r#""Po\nng""#).contains("invisible"));
        assert!(wrong(r#""Up""#, r#""""#).contains("1 to 20"));
        assert!(wrong(r#""w""#, r#""s""#).contains("belongs to one"));
        for key in ["escape", "tab", "enter", "cmd-w", "W", "é", ""] {
            assert!(
                wrong(r#""w""#, &format!("{key:?}")).contains("a key is"),
                "{key}"
            );
        }
        assert!(wrong("ticks = 30", "ticks = 30\ninternet = true").contains("internet"));
        assert!(Note::read(&[0xff]).is_err());
        assert!(Note::read(&vec![b' '; MAX_NOTE + 1]).is_err());
    }

    #[test]
    fn a_game_is_its_note_and_two_halves() {
        let folder = tempfile::tempdir().unwrap();
        let put = |name: &str, bytes: &[u8]| std::fs::write(folder.path().join(name), bytes);
        put(NOTE, GOOD.as_bytes()).unwrap();
        put(RULES_HALF, b"rules").unwrap();
        put("readme.md", b"stays out").unwrap();
        let packed = |folder| yapp_game_package::pack(folder, &RULES).unwrap();
        let read = |bytes| Game::read(&Package::read(bytes, &RULES).unwrap());
        let half = read(packed(folder.path()).bytes);
        assert!(matches!(half, Err(Error::Missing(SCREEN_HALF))));

        put(SCREEN_HALF, b"screen").unwrap();
        let whole = packed(folder.path());
        assert_eq!(whole.left_out, ["readme.md"]);
        let game = read(whole.bytes).unwrap();
        assert_eq!(
            (&game.rules[..], &game.screen[..]),
            (&b"rules"[..], &b"screen"[..])
        );

        put(SCREEN_HALF, &vec![0; MAX_HALF + 1]).unwrap();
        let large = read(packed(folder.path()).bytes);
        assert!(matches!(large, Err(Error::TooLarge(SCREEN_HALF))));
    }
}
