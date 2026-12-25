//! What the server says of a game its people can play (docs/plans/2026-12-24-web-games.md).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::has_hidden_characters;

/// Most games one server offers.
pub const MAX_GAMES: usize = 50;

/// How many people can sit at games in one channel at once.
pub const MAX_GAME_SEATS: usize = 100;
/// Longest name of a game, its maker, version or licence, in characters.
pub const MAX_GAME_LABEL_CHARS: usize = 60;

/// A game's name, its maker, version or licence: 1 to 60 characters once trimmed, none of
/// them invisible.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct GameLabel(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GameLabelError {
    #[error("this is 1 to {MAX_GAME_LABEL_CHARS} characters")]
    Length,
    #[error("this can't contain control or invisible characters")]
    Hidden,
}

impl GameLabel {
    pub fn parse(s: &str) -> Result<GameLabel, GameLabelError> {
        let s = s.trim();
        if !(1..=MAX_GAME_LABEL_CHARS).contains(&s.chars().count()) {
            return Err(GameLabelError::Length);
        }
        if s.chars().any(char::is_control) || has_hidden_characters(s) {
            return Err(GameLabelError::Hidden);
        }
        Ok(GameLabel(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GameLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for GameLabel {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        GameLabel::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// The SHA-256 of a game's package, in lowercase hex: which package was approved. It's part of
/// an address and of a file's name, so it's never anything else.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct GameDigest(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a package's digest is 64 lowercase hex digits")]
pub struct GameDigestError;

impl GameDigest {
    pub fn parse(s: &str) -> Result<GameDigest, GameDigestError> {
        let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        match s.len() == 64 && s.bytes().all(hex) {
            true => Ok(GameDigest(s.to_owned())),
            false => Err(GameDigestError),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GameDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for GameDigest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        GameDigest::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_short_text_people_can_see() {
        assert_eq!(GameLabel::parse(" 2048 ").unwrap().as_str(), "2048");
        assert!(GameLabel::parse(&"é".repeat(60)).is_ok());
        for bad in ["", "  ", &"é".repeat(61)] {
            assert_eq!(GameLabel::parse(bad), Err(GameLabelError::Length));
        }
        for bad in ["20\n48", "20\u{200b}48", "\u{202e}8402"] {
            assert_eq!(GameLabel::parse(bad), Err(GameLabelError::Hidden));
        }
    }

    #[test]
    fn a_digest_is_never_a_path() {
        assert!(GameDigest::parse(&"0f".repeat(32)).is_ok());
        let up = format!("../{}", "a".repeat(61));
        for bad in ["", &"0F".repeat(32), &"0".repeat(63), &"0".repeat(65), &up] {
            assert_eq!(GameDigest::parse(bad), Err(GameDigestError), "{bad}");
        }
    }
}
