use serde::{Deserialize, Serialize};

/// Maximum message body length in Unicode scalar values.
pub const MAX_BODY_CHARS: usize = 4000;
/// Maximum message body size in UTF-8 bytes (defence in depth; with at most four bytes
/// per scalar the character limit binds first).
pub const MAX_BODY_BYTES: usize = 16384;

// The byte bound must never be tighter than the worst case of the character bound.
const _: () = assert!(MAX_BODY_BYTES >= MAX_BODY_CHARS * 4);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BodyError {
    #[error("message is empty")]
    Empty,
    #[error("message has {chars} characters; the limit is {MAX_BODY_CHARS}")]
    TooManyChars { chars: usize },
    #[error("message is {bytes} bytes; the limit is {MAX_BODY_BYTES}")]
    TooManyBytes { bytes: usize },
    #[error("message contains a NUL character")]
    ContainsNul,
}

/// A validated message body: non-empty after trimming, within limits, no NUL,
/// line endings normalized to LF.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct MessageBody(String);

impl MessageBody {
    pub fn parse(input: &str) -> Result<Self, BodyError> {
        if input.contains('\0') {
            return Err(BodyError::ContainsNul);
        }
        let normalized = input.replace("\r\n", "\n");
        if normalized.trim().is_empty() {
            return Err(BodyError::Empty);
        }
        let chars = normalized.chars().count();
        if chars > MAX_BODY_CHARS {
            return Err(BodyError::TooManyChars { chars });
        }
        if normalized.len() > MAX_BODY_BYTES {
            return Err(BodyError::TooManyBytes {
                bytes: normalized.len(),
            });
        }
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl<'de> Deserialize<'de> for MessageBody {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        MessageBody::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UsernameError {
    #[error("username must be 2 to 32 characters")]
    Length,
    #[error("username may contain only a-z, 0-9, '_', '.' and '-'")]
    Characters,
}

/// An instance-scoped username, stored ASCII-lowercased. Never globally unique (ADR-0003).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Username(String);

impl Username {
    pub fn parse(input: &str) -> Result<Self, UsernameError> {
        let lower = input.to_ascii_lowercase();
        if !lower
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'))
        {
            return Err(UsernameError::Characters);
        }
        if !(2..=32).contains(&lower.len()) {
            return Err(UsernameError::Length);
        }
        Ok(Self(lower))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Username {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Username::parse(&s).map_err(serde::de::Error::custom)
    }
}
