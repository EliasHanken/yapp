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
/// no hidden characters ([`has_hidden_characters`]).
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

pub(crate) enum LineError {
    Empty,
    Control,
    TooLong,
}

/// Does `text` hold a character that is invisible or breaks a line, so that it could
/// pass for other text? Names people see must not. That is every character in the
/// Unicode general categories Cc (controls), Zl and Zp (line and paragraph separators)
/// and Cf (formats: zero-width characters, text-direction marks, the byte order mark,
/// the soft hyphen, tags), except where a format character does visible work:
///
/// - a zero-width joiner (U+200D) inside an emoji sequence, between two emoji
///   (`👨‍👩‍👧`, `🏳️‍🌈`);
/// - a zero-width non-joiner (U+200C) between two letters or marks of a script that uses
///   it (Arabic, with Persian and Urdu; Syriac; the Indic scripts and Sinhala), never in
///   Latin, Greek or Cyrillic, where it would only hide;
/// - the tags of the three subdivision flags in Unicode's recommended set: England,
///   Scotland and Wales (U+1F3F4, the tags `gbeng`, `gbsct` or `gbwls`, U+E007F). Tag
///   characters spell ASCII invisibly, so no other tag sequence passes: a name must not
///   smuggle text that people can't see but a program reading it would.
///
/// Anything else in Cf is refused, and so is a joiner or tag out of place (at either end,
/// doubled, next to a space, a lone tag).
pub fn has_hidden_characters(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == BLACK_FLAG
            && let Some(end) = flag_tags_end(&chars, i + 1)
        {
            i = end;
            continue;
        }
        if is_hidden_char(chars[i]) && !is_joining(&chars, i) {
            return true;
        }
        i += 1;
    }
    false
}

const ZWJ: char = '\u{200D}';
const ZWNJ: char = '\u{200C}';
const BLACK_FLAG: char = '\u{1F3F4}';
const CANCEL_TAG: char = '\u{E007F}';
const EMOJI_PRESENTATION: char = '\u{FE0F}';

/// Cc, Cf, Zl or Zp: the categories [`has_hidden_characters`] starts from.
fn is_hidden_char(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    matches!(
        c.general_category(),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    )
}

/// The subdivision flags whose tags are let through, as the text their tags spell.
const FLAG_TAGS: [&str; 3] = ["gbeng", "gbsct", "gbwls"];

/// Where one of [`FLAG_TAGS`]'s sequences starting at `start` ends (one past the cancel
/// tag), if one starts there.
fn flag_tags_end(chars: &[char], start: usize) -> Option<usize> {
    FLAG_TAGS.iter().find_map(|tags| {
        let end = start + tags.len();
        let spelled = chars
            .get(start..end)?
            .iter()
            .zip(tags.chars())
            .all(|(c, t)| u32::from(*c) == 0xE0000 + u32::from(t));
        (spelled && chars.get(end) == Some(&CANCEL_TAG)).then_some(end + 1)
    })
}

/// Is the joiner or non-joiner at `i` doing visible work where it is?
fn is_joining(chars: &[char], i: usize) -> bool {
    let next = chars.get(i + 1).copied();
    match chars[i] {
        ZWJ => ends_an_emoji(&chars[..i]) && next.is_some_and(is_pictographic),
        ZWNJ => i > 0 && uses_non_joiner(chars[i - 1]) && next.is_some_and(uses_non_joiner),
        _ => false,
    }
}

/// Does `before` end with an emoji: a pictograph, or one followed by its emoji
/// presentation selector or a skin-tone modifier?
fn ends_an_emoji(before: &[char]) -> bool {
    match before {
        [.., base, EMOJI_PRESENTATION] | [.., base, '\u{1F3FB}'..='\u{1F3FF}'] => {
            is_pictographic(*base)
        }
        [.., last] => is_pictographic(*last),
        [] => false,
    }
}

/// An emoji's picture, standing in for Unicode's Extended_Pictographic, which the
/// properties crate doesn't carry: `Emoji=Yes`, less what only builds other emoji
/// (digits, `#`, `*`, regional indicators, skin-tone modifiers).
fn is_pictographic(c: char) -> bool {
    use unicode_properties::UnicodeEmoji;
    !c.is_ascii()
        && c.is_emoji_char()
        && !('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
        && !('\u{1F3FB}'..='\u{1F3FF}').contains(&c)
}

/// A letter or mark of a script whose writing uses the zero-width non-joiner.
fn uses_non_joiner(c: char) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    // By block: Arabic (with Persian and Urdu letters), Syriac, Arabic Supplement,
    // Arabic Extended-B and -A; Devanagari through Malayalam; Sinhala.
    let script = matches!(
        c,
        '\u{0600}'..='\u{077F}' | '\u{0870}'..='\u{08FF}' | '\u{0900}'..='\u{0DFF}'
    );
    script
        && matches!(
            c.general_category_group(),
            GeneralCategoryGroup::Letter | GeneralCategoryGroup::Mark
        )
}

/// `input` trimmed, if it is non-empty, has no hidden characters
/// ([`has_hidden_characters`], so no line breaks) and is at most `max` characters long.
pub(crate) fn single_line(input: &str, max: usize) -> Result<String, LineError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(LineError::Empty);
    }
    if has_hidden_characters(trimmed) {
        return Err(LineError::Control);
    }
    if trimmed.chars().count() > max {
        return Err(LineError::TooLong);
    }
    Ok(trimmed.to_owned())
}

/// Longest role name, in Unicode scalar values.
pub const MAX_ROLE_NAME_CHARS: usize = 32;

/// Names a custom role can't have: the built-in ones, which it could be taken for.
const BUILT_IN_ROLE_NAMES: [&str; 5] = ["owner", "admin", "moderator", "member", "everyone"];

/// What `name` is written as after an `@`: its letters and digits (any script) in lower
/// case, with one `-` for whatever is between them. `None` when that leaves nothing.
fn role_handle(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric());
    let handle = words
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    (!handle.is_empty()).then_some(handle)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RoleNameError {
    #[error("a role needs a name")]
    Empty,
    #[error("a role's name is at most {MAX_ROLE_NAME_CHARS} characters")]
    TooLong,
    #[error("a role's name can't have hidden characters")]
    Control,
    #[error("that's the name of a role every workspace has")]
    BuiltIn,
}

/// A custom role's name: trimmed, 1 to 32 characters, single line, with no hidden
/// characters ([`has_hidden_characters`]), and not a built-in role's, however it's written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct RoleName(String);

impl RoleName {
    pub fn parse(input: &str) -> Result<Self, RoleNameError> {
        match single_line(input, MAX_ROLE_NAME_CHARS) {
            Ok(name)
                if role_handle(&name)
                    .is_some_and(|h| BUILT_IN_ROLE_NAMES.contains(&h.as_str())) =>
            {
                Err(RoleNameError::BuiltIn)
            }
            Ok(name) => Ok(Self(name)),
            Err(LineError::Empty) => Err(RoleNameError::Empty),
            Err(LineError::Control) => Err(RoleNameError::Control),
            Err(LineError::TooLong) => Err(RoleNameError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What it's mentioned as: "Raid team" is `@raid-team`. `None` for a name without a
    /// letter or digit, which can't be mentioned. No two roles of a workspace share one.
    pub fn handle(&self) -> Option<String> {
        role_handle(&self.0)
    }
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
