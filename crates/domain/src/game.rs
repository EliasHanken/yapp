//! What the server says of a game its people can play (docs/plans/2026-12-24-web-games.md).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::{has_hidden_characters, only_whats_drawn};

/// Most games one server offers.
pub const MAX_GAMES: usize = 50;

/// How many people can sit at games in one channel at once.
pub const MAX_GAME_SEATS: usize = 100;
/// Longest name of a game, its maker, version or licence, in characters.
pub const MAX_GAME_LABEL_CHARS: usize = 60;

/// Longest thing a game says about how it goes for somebody, in characters.
pub const MAX_GAME_SCORE_CHARS: usize = 40;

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

/// How it goes for somebody at a game, as the game says it ("4 of 6 tries"): 1 to 40 characters
/// once trimmed, none of them invisible. Nobody has checked it, so it's only ever shown as
/// something the game said. What somebody plays is in no log: its `Debug` tells the size alone.
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct GameScore(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GameScoreError {
    #[error("this is 1 to {MAX_GAME_SCORE_CHARS} characters")]
    Length,
    #[error("this can't contain control or invisible characters")]
    Hidden,
}

impl GameScore {
    pub fn parse(s: &str) -> Result<GameScore, GameScoreError> {
        // Before it's trimmed: a line's end at its edge is refused too.
        if s.chars().any(char::is_control) || has_hidden_characters(s) {
            return Err(GameScoreError::Hidden);
        }
        let s = s.trim();
        if !(1..=MAX_GAME_SCORE_CHARS).contains(&s.chars().count()) {
            return Err(GameScoreError::Length);
        }
        // Fillers and the empty braille pattern: a line that looks as if nothing stood there.
        let blank = |c: char| c.is_whitespace() || c == '\u{2800}';
        if only_whats_drawn(s).chars().all(blank) {
            return Err(GameScoreError::Hidden);
        }
        Ok(GameScore(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for GameScore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GameScore({} bytes)", self.0.len())
    }
}

impl<'de> Deserialize<'de> for GameScore {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        GameScore::parse(&s).map_err(serde::de::Error::custom)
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
    fn a_score_is_short_text_people_can_see_and_is_never_printed() {
        let score = GameScore::parse(" 4 of 6 tries ").unwrap();
        assert_eq!(score.as_str(), "4 of 6 tries");
        assert_eq!(format!("{score:?}"), "GameScore(12 bytes)");
        assert!(GameScore::parse(&"é".repeat(40)).is_ok());
        for bad in ["", "  ", &"é".repeat(41)] {
            assert_eq!(GameScore::parse(bad), Err(GameScoreError::Length));
        }
        for bad in ["4\n6", "46\n", "4\u{200b}6", "\u{202e}64", "4\u{85}6"] {
            assert_eq!(GameScore::parse(bad), Err(GameScoreError::Hidden));
        }
        for empty in ["\u{3164}", "\u{2800} \u{2800}", "\u{ffa0}\u{fe0f}"] {
            assert_eq!(GameScore::parse(empty), Err(GameScoreError::Hidden));
        }
        assert!(GameScore::parse("❤️ 3").is_ok());
        assert!(serde_json::from_str::<GameScore>("\"4\\n6\"").is_err());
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
