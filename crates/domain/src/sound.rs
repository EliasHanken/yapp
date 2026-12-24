//! The soundboard's sounds (docs/plans/2026-12-22-soundboard.md): short ones that belong to
//! a workspace, played in its voice rooms.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::has_hidden_characters;

/// Most sounds one workspace may have.
pub const MAX_SOUNDS_PER_WORKSPACE: usize = 30;
/// Longest name of a sound, in characters.
pub const MAX_SOUND_NAME_CHARS: usize = 32;

/// A sound's name: what it's searched by, and what people read when someone plays it. 1 to
/// 32 characters once trimmed, none of them invisible.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct SoundName(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SoundNameError {
    #[error("a sound's name is 1 to {MAX_SOUND_NAME_CHARS} characters")]
    Length,
    #[error("a sound's name can't contain control or invisible characters")]
    Hidden,
}

impl SoundName {
    pub fn parse(s: &str) -> Result<SoundName, SoundNameError> {
        let s = s.trim();
        if !(1..=MAX_SOUND_NAME_CHARS).contains(&s.chars().count()) {
            return Err(SoundNameError::Length);
        }
        if s.chars().any(char::is_control) || has_hidden_characters(s) {
            return Err(SoundNameError::Hidden);
        }
        Ok(SoundName(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SoundName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SoundName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        SoundName::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_trimmed_text_people_can_see() {
        assert_eq!(
            SoundName::parse("  Drum roll ").unwrap().as_str(),
            "Drum roll"
        );
        assert!(SoundName::parse("Bö's skratt 🎉").is_ok());
        assert!(SoundName::parse(&"é".repeat(32)).is_ok());
        for bad in ["", "   ", &"é".repeat(33)] {
            assert_eq!(
                SoundName::parse(bad),
                Err(SoundNameError::Length),
                "{bad:?}"
            );
        }
        for bad in ["two\nlines", "Air\u{200b}horn", "\u{202e}nrohriA"] {
            assert_eq!(
                SoundName::parse(bad),
                Err(SoundNameError::Hidden),
                "{bad:?}"
            );
        }
    }
}
