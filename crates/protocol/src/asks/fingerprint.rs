//! The fingerprint of a card: what a yes is for, and nothing else. Its bytes are written down in
//! ADR-0016 ("What is frozen"), with examples in `tests/ask_cards.txt`.

use std::fmt;
use std::str::FromStr;

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use time::OffsetDateTime;
use yapp_domain::{COMMAND_NAME_CHARS, MAX_BODY_CHARS, MAX_DISPLAY_NAME_CHARS, only_whats_drawn};

use super::{AskAfter, AskAnswerers, AskCardDto, AskDoer, CanUndo, Exactly, Undo};

/// The number of this form of a card. It's in the fingerprint, so no yes to a card of one form
/// is good for one of another.
pub const ASK_FORMAT: u32 = 1;

/// The longest each may be, in Unicode scalar values.
pub const MAX_ASK_TITLE_CHARS: usize = 100;
pub const MAX_ASK_TO_CHARS: usize = 100;
pub const MAX_ASK_TEXT_CHARS: usize = MAX_BODY_CHARS;
pub const MAX_ASK_YES_CHARS: usize = 24;
pub const MAX_ASK_HOW_CHARS: usize = 200;
pub const MAX_ASK_WHY_CHARS: usize = 300;
/// Of an action's id and title: what a manifest takes.
pub const MAX_ASK_ACTION_CHARS: usize = 32;
pub const MAX_ASK_ACTION_TITLE_CHARS: usize = 60;
/// Of the line with an answer, and of the bot's last one. Neither is on the card.
pub const MAX_ASK_SAYS_CHARS: usize = 200;

/// Why a card has no fingerprint, so that nobody can say yes to it. It names the field, as it's
/// called on the wire, and never says what's in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AskCardError {
    #[error("{0} is empty: write something, or leave it out if it may be")]
    Empty(&'static str),
    #[error("{0} is at most {1} characters")]
    TooLong(&'static str, usize),
    #[error(
        "{0} has a character that nobody sees or that turns the text round (a tab is one, and so \
         is a line break outside of the exact text)"
    )]
    Hidden(&'static str),
    #[error("action is an id: 1 to 32 of a to z, 0 to 9, - and _")]
    Action,
    #[error("say how it can be undone")]
    UndoneHow,
    #[error("until has to be in whole seconds, and after 1970")]
    Until,
    #[error("this version can't read all of the card")]
    Newer,
}

impl AskCardDto {
    /// What a yes to this card is for: SHA-256 over all of it, made the same way by the server,
    /// the app and the bot kit. Two cards that differ in anything have two fingerprints.
    ///
    /// Refused if a person couldn't see the card as it is. Nothing is tidied first, or two sides
    /// could hold different texts and think them the same.
    pub fn fingerprint(&self) -> Result<AskFingerprint, AskCardError> {
        let mut hash = [0; 32];
        hash.copy_from_slice(digest(&SHA256, &self.bytes()?).as_ref());
        Ok(AskFingerprint(hash))
    }

    /// `yapp-ask` and a zero byte, then for each field that's there, by rising number: the
    /// number, the value's length in four bytes and the value. Numbers have their largest byte
    /// first.
    fn bytes(&self) -> Result<Vec<u8>, AskCardError> {
        // Every field by its name: a new one doesn't compile until it's in here.
        let Self {
            format,
            ask_id,
            channel_id,
            bot,
            bot_name,
            does,
            action,
            action_title,
            title,
            to,
            exactly: Exactly::Text { text },
            yes,
            undo: Undo { can, how },
            why,
            until,
            answered_by,
            yeses,
            after,
        } = self;
        if (*format, *yeses) != (ASK_FORMAT, 1) {
            return Err(AskCardError::Newer);
        }
        if *can == CanUndo::Yes && how.is_none() {
            return Err(AskCardError::UndoneHow);
        }
        let AskDoer::Bot = does;
        let AskAnswerers::Admins = answered_by;
        let can: &[u8] = match can {
            CanUndo::No => b"no",
            CanUndo::Yes => b"yes",
            CanUndo::BotDoesntKnow => b"unknown",
        };

        let mut to_hash = Fields(b"yapp-ask\0".to_vec());
        to_hash.add(1, &format.to_be_bytes());
        to_hash.add(2, ask_id.as_uuid().as_bytes());
        to_hash.add(3, channel_id.as_uuid().as_bytes());
        to_hash.add(4, bot.as_uuid().as_bytes());
        to_hash.line(5, "bot_name", bot_name, MAX_DISPLAY_NAME_CHARS)?;
        to_hash.add(6, b"bot");
        to_hash.line(7, "title", title, MAX_ASK_TITLE_CHARS)?;
        to_hash.line(8, "to", to, MAX_ASK_TO_CHARS)?;
        to_hash.add(9, b"text");
        check("exactly", text, text.split('\n'), MAX_ASK_TEXT_CHARS)?;
        to_hash.add(10, text.as_bytes());
        to_hash.line(11, "yes", yes, MAX_ASK_YES_CHARS)?;
        to_hash.add(12, can);
        to_hash.line(13, "undo.how", how, MAX_ASK_HOW_CHARS)?;
        to_hash.line(14, "why", why, MAX_ASK_WHY_CHARS)?;
        to_hash.add(15, &whole_seconds(*until)?.to_be_bytes());
        to_hash.add(16, b"admins");
        to_hash.add(17, &yeses.to_be_bytes());
        if let Some(after) = after {
            to_hash.add(18, after.user().as_uuid().as_bytes());
            match after {
                AskAfter::Command { user: _, name } => {
                    to_hash.add(19, b"command");
                    to_hash.line(20, "after.name", name, COMMAND_NAME_CHARS)?;
                }
                AskAfter::Press { user: _ } => to_hash.add(19, b"press"),
            }
        }
        if !is_action(action) {
            return Err(AskCardError::Action);
        }
        to_hash.add(21, action.as_bytes());
        to_hash.line(22, "action_title", action_title, MAX_ASK_ACTION_TITLE_CHARS)?;
        Ok(to_hash.0)
    }
}

struct Fields(Vec<u8>);

impl Fields {
    fn add(&mut self, number: u8, value: &[u8]) {
        let length = u32::try_from(value.len()).expect("a checked text is a few thousand long");
        self.0.push(number);
        self.0.extend_from_slice(&length.to_be_bytes());
        self.0.extend_from_slice(value);
    }

    /// A text on one line, if it's there.
    fn line<'a>(
        &mut self,
        number: u8,
        name: &'static str,
        text: impl Into<Option<&'a String>>,
        max: usize,
    ) -> Result<(), AskCardError> {
        if let Some(text) = text.into() {
            check_line(name, text, max)?;
            self.add(number, text.as_bytes());
        }
        Ok(())
    }
}

/// Can `text`, called `name` on the wire, be shown on one line as it is?
pub fn check_line(name: &'static str, text: &str, max: usize) -> Result<(), AskCardError> {
    check(name, text, [text], max)
}

/// Can `text`, which is these `lines`, be shown as it is? Hidden characters are those that
/// [`only_whats_drawn`] leaves out, so a joiner inside an emoji or a Persian word may stay.
/// Letters that look like others aren't found.
fn check<'a>(
    name: &'static str,
    text: &str,
    lines: impl IntoIterator<Item = &'a str>,
    max: usize,
) -> Result<(), AskCardError> {
    if text.chars().all(is_blank) {
        return Err(AskCardError::Empty(name));
    }
    if text.chars().count() > max {
        return Err(AskCardError::TooLong(name, max));
    }
    if lines.into_iter().any(|line| only_whats_drawn(line) != line) {
        return Err(AskCardError::Hidden(name));
    }
    Ok(())
}

/// Can `id` be an action's, by the manifest's rule for one?
fn is_action(id: &str) -> bool {
    (1..=MAX_ASK_ACTION_CHARS).contains(&id.len())
        && (id.bytes()).all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

/// White space, or the Braille sign without a dot, which is drawn as one.
fn is_blank(c: char) -> bool {
    c.is_whitespace() || c == '\u{2800}'
}

fn whole_seconds(until: OffsetDateTime) -> Result<u64, AskCardError> {
    if until.nanosecond() != 0 {
        return Err(AskCardError::Until);
    }
    u64::try_from(until.unix_timestamp()).map_err(|_| AskCardError::Until)
}

/// SHA-256 of a card, as [`AskCardDto::fingerprint`] makes it. On the wire, 64 digits of
/// lowercase hexadecimal.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct AskFingerprint([u8; 32]);

impl AskFingerprint {
    /// One that was kept.
    pub const fn from_bytes(hash: [u8; 32]) -> Self {
        Self(hash)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a fingerprint is 64 digits of lowercase hexadecimal")]
pub struct NotAFingerprint;

impl FromStr for AskFingerprint {
    type Err = NotAFingerprint;

    fn from_str(text: &str) -> Result<Self, NotAFingerprint> {
        let digit = |c: u8| match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            _ => Err(NotAFingerprint),
        };
        let digits: &[u8; 64] = text.as_bytes().try_into().map_err(|_| NotAFingerprint)?;
        let mut hash = [0; 32];
        for (byte, pair) in hash.iter_mut().zip(digits.as_chunks::<2>().0) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Ok(Self(hash))
    }
}

impl fmt::Display for AskFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for AskFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AskFingerprint({self})")
    }
}

impl Serialize for AskFingerprint {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for AskFingerprint {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from)?.parse().map_err(D::Error::custom)
    }
}

#[cfg(test)]
#[path = "fingerprint_tests.rs"]
mod tests;
