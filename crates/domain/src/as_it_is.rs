//! Words that people decide by: shown as they are, or refused. What an app asks a yes for is in its
//! manifest, for an admin to approve, and on the card of each ask, so both go by this one rule.

use crate::only_whats_drawn;

/// The longest title of something an app asks a yes for, such as "Send an order".
pub const MAX_ACTION_TITLE_CHARS: usize = 60;

/// Why a text can't be shown as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAsItIs {
    /// There's nothing to see in it.
    Empty,
    TooLong,
    /// It has a character that nobody sees, or that turns the text round.
    Hidden,
}

/// Can `text`, of at most `max` characters, be shown on one line as it is?
///
/// Hidden characters are those that [`only_whats_drawn`] leaves out, so a joiner inside an emoji or
/// a Persian word may stay. Letters that look like others aren't found.
pub fn line_as_it_is(text: &str, max: usize) -> Result<(), NotAsItIs> {
    as_it_is(text, [text], max)
}

/// [`line_as_it_is`] for a text that may have line breaks.
pub fn lines_as_they_are(text: &str, max: usize) -> Result<(), NotAsItIs> {
    as_it_is(text, text.split('\n'), max)
}

fn as_it_is<'a>(
    text: &str,
    lines: impl IntoIterator<Item = &'a str>,
    max: usize,
) -> Result<(), NotAsItIs> {
    if text.chars().all(is_blank) {
        return Err(NotAsItIs::Empty);
    }
    if text.chars().count() > max {
        return Err(NotAsItIs::TooLong);
    }
    if lines.into_iter().any(|line| only_whats_drawn(line) != line) {
        return Err(NotAsItIs::Hidden);
    }
    Ok(())
}

/// `text` as people read it, whatever its gaps are made of and however wide they are: a space each,
/// and none at the ends. To compare two, not to change one.
pub fn with_plain_gaps(text: &str) -> String {
    let words: Vec<&str> = text
        .split(is_blank)
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ")
}

/// White space, or the Braille sign without a dot, which is drawn as one.
fn is_blank(c: char) -> bool {
    c.is_whitespace() || c == '\u{2800}'
}
