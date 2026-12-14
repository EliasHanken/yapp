//! Stickers (M1.5 slice 5): images sent on their own, from a workspace's collection
//! (kept by its owners and admins) or your own (only you see and manage them).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// Largest sticker image.
pub const MAX_STICKER_BYTES: u64 = 512 * 1024;
/// Most stickers one workspace may have.
pub const MAX_STICKERS_PER_WORKSPACE: usize = 100;
/// Most personal stickers one person may have.
pub const MAX_PERSONAL_STICKERS: usize = 50;

/// A sticker's name: what it's searched by and read out as. 1 to 32 characters once
/// trimmed, no control characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct StickerName(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StickerNameError {
    #[error("a sticker's name is 1 to 32 characters")]
    Length,
    #[error("a sticker's name can't contain control characters")]
    Control,
}

impl StickerName {
    pub fn parse(s: &str) -> Result<StickerName, StickerNameError> {
        let s = s.trim();
        if !(1..=32).contains(&s.chars().count()) {
            return Err(StickerNameError::Length);
        }
        if s.chars().any(char::is_control) {
            return Err(StickerNameError::Control);
        }
        Ok(StickerName(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for StickerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for StickerName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        StickerName::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_trimmed_text() {
        assert_eq!(
            StickerName::parse("  Thumbs up! ").unwrap().as_str(),
            "Thumbs up!"
        );
        assert!(StickerName::parse("ÅÄÖ 🎉").is_ok());
        assert!(
            StickerName::parse(&"é".repeat(32)).is_ok(),
            "characters, not bytes"
        );
        assert_eq!(StickerName::parse("   "), Err(StickerNameError::Length));
        assert_eq!(
            StickerName::parse(&"x".repeat(33)),
            Err(StickerNameError::Length)
        );
        assert_eq!(StickerName::parse("a\nb"), Err(StickerNameError::Control));
    }
}
