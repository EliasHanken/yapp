//! Reactions (M1.5 slice 1): one emoji from one person on one message.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::CustomEmojiName;

/// Most different emoji on one message.
pub const MAX_REACTIONS_PER_MESSAGE: usize = 20;

/// A reaction's emoji: one standard Unicode emoji, stored in its fully qualified form so
/// that, say, a heart with and without the emoji presentation selector count together;
/// or a workspace custom emoji as `:name:` (M1.5 slice 3), which the server checks
/// exists where the message is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct ReactionEmoji(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReactionError {
    #[error("a reaction must be one emoji, or a custom emoji's :name:")]
    NotAnEmoji,
}

impl ReactionEmoji {
    pub fn parse(s: &str) -> Result<ReactionEmoji, ReactionError> {
        let s = s.trim();
        if let Some(name) = s.strip_prefix(':').and_then(|s| s.strip_suffix(':')) {
            let name = CustomEmojiName::parse(name).map_err(|_| ReactionError::NotAnEmoji)?;
            return Ok(ReactionEmoji(format!(":{name}:")));
        }
        let emoji = emojis::get(s).ok_or(ReactionError::NotAnEmoji)?;
        Ok(ReactionEmoji(emoji.as_str().to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The workspace custom emoji this is, if it isn't a standard one.
    pub fn custom_name(&self) -> Option<CustomEmojiName> {
        let name = self.0.strip_prefix(':')?.strip_suffix(':')?;
        CustomEmojiName::parse(name).ok()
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
    fn a_custom_emoji_name_in_colons_is_a_reaction() {
        let r = ReactionEmoji::parse(":party_parrot:").unwrap();
        assert_eq!(r.as_str(), ":party_parrot:");
        assert_eq!(
            r.custom_name().map(|n| n.to_string()).as_deref(),
            Some("party_parrot")
        );
        assert_eq!(ReactionEmoji::parse("👍").unwrap().custom_name(), None);
        assert!(ReactionEmoji::parse(":Party:").is_err());
        assert!(
            ReactionEmoji::parse("party_parrot").is_err(),
            "colons needed"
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
