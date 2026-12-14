//! Workspace custom emoji (M1.5 slice 3): small images owners and admins add under a
//! `:name:`, usable in the workspace's messages and reactions.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// Most custom emoji one workspace may have.
pub const MAX_CUSTOM_EMOJI_PER_WORKSPACE: usize = 200;
/// Largest custom emoji image.
pub const MAX_CUSTOM_EMOJI_BYTES: u64 = 256 * 1024;

/// A custom emoji's name, as typed between colons: 2 to 32 of `a-z`, `0-9` and `_`, and
/// not a standard emoji's shortcode (so `:smile:` always means the same thing).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct CustomEmojiName(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CustomEmojiNameError {
    #[error("an emoji name is 2 to 32 lowercase letters, digits or underscores")]
    Malformed,
    #[error("that name is a standard emoji's shortcode")]
    Standard,
}

impl CustomEmojiName {
    pub fn parse(s: &str) -> Result<CustomEmojiName, CustomEmojiNameError> {
        let well_formed = (2..=32).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !well_formed {
            return Err(CustomEmojiNameError::Malformed);
        }
        if emojis::get_by_shortcode(s).is_some() {
            return Err(CustomEmojiNameError::Standard);
        }
        Ok(CustomEmojiName(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CustomEmojiName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CustomEmojiName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        CustomEmojiName::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_lowercase_words() {
        assert_eq!(
            CustomEmojiName::parse("party_parrot").unwrap().as_str(),
            "party_parrot"
        );
        assert!(CustomEmojiName::parse("ok2").is_ok());
        for bad in [
            "",
            "a",
            "Party",
            "has space",
            "dash-ed",
            ":colon:",
            &"x".repeat(33),
        ] {
            assert_eq!(
                CustomEmojiName::parse(bad),
                Err(CustomEmojiNameError::Malformed),
                "{bad:?}"
            );
        }
        assert!(CustomEmojiName::parse(&"x".repeat(32)).is_ok());
    }

    #[test]
    fn standard_shortcodes_are_taken() {
        assert_eq!(
            CustomEmojiName::parse("smile"),
            Err(CustomEmojiNameError::Standard)
        );
        assert_eq!(
            CustomEmojiName::parse("thumbsup"),
            Err(CustomEmojiNameError::Standard)
        );
    }
}
