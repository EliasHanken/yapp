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

    /// As [`parse`](Self::parse), but blank text is `None` rather than an error: a
    /// message with files needs no text.
    pub fn parse_optional(input: &str) -> Result<Option<Self>, BodyError> {
        match Self::parse(input) {
            Err(BodyError::Empty) => Ok(None),
            other => other.map(Some),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Longest stored file name, in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;

/// A file name safe to store and show: no directories, control or bidi-override
/// characters, or surrounding spaces; at most [`MAX_FILE_NAME_BYTES`]; "file" if nothing
/// is left.
pub fn clean_file_name(input: &str) -> String {
    let last = input.rsplit(['/', '\\']).next().unwrap_or_default();
    let kept: String = last
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c))
        .collect();
    let mut name = kept.trim();
    if name.len() > MAX_FILE_NAME_BYTES {
        let mut cut = MAX_FILE_NAME_BYTES;
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name = name[..cut].trim_end();
    }
    match name {
        "" | "." | ".." => "file".to_owned(),
        n => n.to_owned(),
    }
}

/// Characters that reorder text on screen (they can disguise `exe.txt` as `txt.exe`).
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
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

/// Password length bounds, in Unicode scalar values.
pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_PASSWORD_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    #[error("password must be at least {MIN_PASSWORD_CHARS} characters")]
    TooShort,
    #[error("password must be at most {MAX_PASSWORD_CHARS} characters")]
    TooLong,
    #[error("password contains a NUL character")]
    ContainsNul,
}

/// A password being set (registration or change): length-checked, never logged.
/// Existing passwords are verified as given, without these rules.
#[derive(Clone, PartialEq, Eq)]
pub struct NewPassword(String);

impl NewPassword {
    pub fn parse(input: &str) -> Result<Self, PasswordError> {
        if input.contains('\0') {
            return Err(PasswordError::ContainsNul);
        }
        let chars = input.chars().count();
        if chars < MIN_PASSWORD_CHARS {
            return Err(PasswordError::TooShort);
        }
        if chars > MAX_PASSWORD_CHARS {
            return Err(PasswordError::TooLong);
        }
        Ok(Self(input.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for NewPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NewPassword(<redacted>)")
    }
}

/// Longest display name, in Unicode scalar values.
pub const MAX_DISPLAY_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DisplayNameError {
    #[error("display name is empty")]
    Empty,
    #[error("display name must be at most {MAX_DISPLAY_NAME_CHARS} characters")]
    TooLong,
    #[error("display name contains a control character")]
    Control,
}

/// The name people see next to messages: trimmed, 1 to 64 characters, single line, with
/// no hidden characters ([`is_hidden_char`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DisplayName(String);

impl DisplayName {
    pub fn parse(input: &str) -> Result<Self, DisplayNameError> {
        match single_line(input, MAX_DISPLAY_NAME_CHARS) {
            Ok(name) => Ok(Self(name)),
            Err(LineError::Empty) => Err(DisplayNameError::Empty),
            Err(LineError::Control) => Err(DisplayNameError::Control),
            Err(LineError::TooLong) => Err(DisplayNameError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub const MAX_BIO_CHARS: usize = 300;
pub const MAX_BIO_LINES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BioError {
    #[error("a bio is at most {MAX_BIO_CHARS} characters")]
    TooLong,
    #[error("a bio is at most {MAX_BIO_LINES} lines")]
    TooManyLines,
    #[error("a bio can't contain control characters")]
    Control,
}

/// A few words about yourself on your profile: trimmed, may be empty, at most
/// [`MAX_BIO_CHARS`] characters on [`MAX_BIO_LINES`] lines (line endings become LF).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Bio(String);

impl Bio {
    pub fn parse(input: &str) -> Result<Self, BioError> {
        let text = input.replace("\r\n", "\n").replace('\r', "\n");
        let text = text.trim();
        if text
            .chars()
            .any(|c| (c.is_control() && c != '\n') || is_bidi_control(c))
        {
            return Err(BioError::Control);
        }
        if text.chars().count() > MAX_BIO_CHARS {
            return Err(BioError::TooLong);
        }
        if text.lines().count() > MAX_BIO_LINES {
            return Err(BioError::TooManyLines);
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

enum LineError {
    Empty,
    Control,
    TooLong,
}

/// Is `c` invisible or a line break, so that text holding it can pass for other text?
/// Every character in the Unicode general categories Cc (controls), Cf (formats: zero-width
/// characters, text-direction marks, the byte order mark, the soft hyphen, tags), Zl and
/// Zp (line and paragraph separators). Names people see must not contain any.
/// (This refuses zero-width joiners, so emoji built from several with them can't be used.)
pub fn is_hidden_char(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    matches!(
        c.general_category(),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    )
}

/// `input` trimmed, if it is non-empty, has no hidden characters ([`is_hidden_char`], so
/// no line breaks) and is at most `max` characters long.
fn single_line(input: &str, max: usize) -> Result<String, LineError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(LineError::Empty);
    }
    if trimmed.chars().any(is_hidden_char) {
        return Err(LineError::Control);
    }
    if trimmed.chars().count() > max {
        return Err(LineError::TooLong);
    }
    Ok(trimmed.to_owned())
}

/// Longest workspace name, in Unicode scalar values.
pub const MAX_WORKSPACE_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkspaceNameError {
    #[error("workspace name is empty")]
    Empty,
    #[error("workspace name must be at most {MAX_WORKSPACE_NAME_CHARS} characters")]
    TooLong,
    #[error("workspace name must be a single line")]
    Control,
}

/// A workspace's name: trimmed, 1 to 64 characters, single line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct WorkspaceName(String);

impl WorkspaceName {
    pub fn parse(input: &str) -> Result<Self, WorkspaceNameError> {
        match single_line(input, MAX_WORKSPACE_NAME_CHARS) {
            Ok(name) => Ok(Self(name)),
            Err(LineError::Empty) => Err(WorkspaceNameError::Empty),
            Err(LineError::Control) => Err(WorkspaceNameError::Control),
            Err(LineError::TooLong) => Err(WorkspaceNameError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Longest channel name, in Unicode scalar values.
pub const MAX_CHANNEL_NAME_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChannelNameError {
    #[error("channel name is empty")]
    Empty,
    #[error("channel name must be at most {MAX_CHANNEL_NAME_CHARS} characters")]
    TooLong,
    #[error("channel names can only use letters, digits, - and _ (not “{0}”)")]
    Character(char),
}

/// A channel's name as shown after `#`: lowercase letters (any script), digits, `-` and
/// `_`, 1 to 80 characters. Parsing normalises what people type: a leading `#` is
/// dropped, letters are lowercased, and runs of spaces become one `-`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ChannelName(String);

impl ChannelName {
    pub fn parse(input: &str) -> Result<Self, ChannelNameError> {
        let trimmed = input.trim();
        let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
        let mut name = String::with_capacity(trimmed.len());
        let mut after_space = false;
        for c in trimmed.chars() {
            if c == ' ' {
                after_space = true;
                continue;
            }
            if after_space {
                name.push('-');
                after_space = false;
            }
            if c.is_alphanumeric() {
                name.extend(c.to_lowercase());
            } else if c == '-' || c == '_' {
                name.push(c);
            } else {
                return Err(ChannelNameError::Character(c));
            }
        }
        if name.is_empty() {
            return Err(ChannelNameError::Empty);
        }
        if name.chars().count() > MAX_CHANNEL_NAME_CHARS {
            return Err(ChannelNameError::TooLong);
        }
        Ok(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
