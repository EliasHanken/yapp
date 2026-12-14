//! Reactions (M1.5 slice 1): one emoji from one person on one message.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// Most different emoji on one message.
pub const MAX_REACTIONS_PER_MESSAGE: usize = 20;

/// A reaction's emoji: one standard Unicode emoji, stored in its fully qualified form so
/// that, say, a heart with and without the emoji presentation selector count together.
/// Workspace custom emoji arrive in M1.5 slice 3.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct ReactionEmoji(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReactionError {
    #[error("a reaction must be one emoji")]
    NotAnEmoji,
}

impl ReactionEmoji {
    pub fn parse(s: &str) -> Result<ReactionEmoji, ReactionError> {
        let emoji = emojis::get(s.trim()).ok_or(ReactionError::NotAnEmoji)?;
        Ok(ReactionEmoji(emoji.as_str().to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReactionEmoji {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ReactionEmoji {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        ReactionEmoji::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_standard_emoji_is_a_reaction() {
        assert_eq!(ReactionEmoji::parse("👍").unwrap().as_str(), "👍");
        assert!(ReactionEmoji::parse("👍🏽").is_ok(), "skin tones");
        assert!(ReactionEmoji::parse("👩‍👩‍👧").is_ok(), "joined sequences");
    }

    #[test]
    fn a_heart_with_or_without_its_selector_is_the_same_reaction() {
        assert_eq!(
            ReactionEmoji::parse("\u{2764}").unwrap(),
            ReactionEmoji::parse("\u{2764}\u{FE0F}").unwrap()
        );
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in ["", "a", "👍👍", ":thumbsup:", "👍 hi", "\u{FE0F}"] {
            assert_eq!(
                ReactionEmoji::parse(bad),
                Err(ReactionError::NotAnEmoji),
                "{bad:?}"
            );
        }
    }
}
