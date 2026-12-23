use serde::Serialize;

use crate::text::{LineError, single_line};

/// Longest name of a channel section, in Unicode scalar values.
pub const MAX_SECTION_NAME_CHARS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SectionNameError {
    #[error("section name is empty")]
    Empty,
    #[error("section name must be at most {MAX_SECTION_NAME_CHARS} characters")]
    TooLong,
    #[error("section name must be a single line without hidden characters")]
    Control,
}

/// What a section of a workspace's channels is called: trimmed, 1 to 40 characters,
/// single line. Two may have the same name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SectionName(String);

impl SectionName {
    pub fn parse(input: &str) -> Result<Self, SectionNameError> {
        match single_line(input, MAX_SECTION_NAME_CHARS) {
            Ok(name) => Ok(Self(name)),
            Err(LineError::Empty) => Err(SectionNameError::Empty),
            Err(LineError::Control) => Err(SectionNameError::Control),
            Err(LineError::TooLong) => Err(SectionNameError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_name_is_one_short_line() {
        let parsed = |s: &str| SectionName::parse(s).map(|n| n.as_str().to_owned());
        assert_eq!(parsed("  Hanging out "), Ok("Hanging out".to_owned()));
        assert_eq!(parsed(" \n "), Err(SectionNameError::Empty));
        assert_eq!(parsed("Work\nPlay"), Err(SectionNameError::Control));
        assert_eq!(parsed("Wo\u{202E}rk"), Err(SectionNameError::Control));
        assert!(parsed(&"é".repeat(40)).is_ok(), "characters, not bytes");
        assert_eq!(parsed(&"é".repeat(41)), Err(SectionNameError::TooLong));
    }
}
