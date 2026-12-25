//! Words from bots: what they may be, and how a panel's are mended.

use yapp_domain::{has_hidden_characters, without_hidden_characters};

/// A label, an option's label or a placeholder, in characters.
pub const LABEL_CHARS: usize = 40;
/// A `custom_id`, an option's value or a row's id, in characters.
pub const CUSTOM_ID_CHARS: usize = 100;
/// A text node, in characters.
pub const TEXT_CHARS: usize = 1_000;
/// Lines in a text node.
pub const TEXT_LINES: usize = 10;

/// What's wrong with something a bot sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrong {
    /// The rule in a few words, as bots with widgets and cards get it.
    pub rule: String,
    /// What was found, and what to do: for whoever makes a panel.
    pub what: String,
    pub fix: String,
}

impl Wrong {
    pub(crate) fn new(
        rule: impl Into<String>,
        what: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Wrong {
            rule: rule.into(),
            what: what.into(),
            fix: fix.into(),
        }
    }
}

/// Text people read on a component: 1 to [`LABEL_CHARS`] characters, not blank, one
/// line, nothing hidden.
pub fn label(text: &str) -> Result<(), String> {
    trimmed_line(text, LABEL_CHARS)
}

/// 1 to `max` characters, not blank, one line without spaces at its ends, nothing hidden.
pub fn trimmed_line(text: &str, max: usize) -> Result<(), String> {
    trimmed_line_ok(text, max).map_err(|wrong| wrong.rule)
}

/// A name sent back to the bot: 1 to [`CUSTOM_ID_CHARS`] visible ASCII characters (no
/// spaces), so it reads the same everywhere and hides nothing.
pub fn custom(id: &str) -> Result<(), String> {
    custom_ok(id).map_err(|wrong| wrong.rule)
}

pub(crate) fn label_ok(text: &str) -> Result<(), Wrong> {
    trimmed_line_ok(text, LABEL_CHARS)
}

fn trimmed_line_ok(text: &str, max: usize) -> Result<(), Wrong> {
    length(text, max)?;
    if text.trim() != text || text.chars().any(char::is_control) {
        return Err(not_one_line("one line, without spaces at either end"));
    }
    nothing_hidden(text)
}

pub(crate) fn custom_ok(id: &str) -> Result<(), Wrong> {
    if id.is_empty() || id.len() > CUSTOM_ID_CHARS || !id.bytes().all(|b| b.is_ascii_graphic()) {
        let rule = format!("1 to {CUSTOM_ID_CHARS} visible ASCII characters, no spaces");
        return Err(Wrong::new(
            &rule,
            "This name can't be used.",
            format!("Use {rule}."),
        ));
    }
    Ok(())
}

/// One line of 1 to `max` characters, not blank, nothing hidden.
pub(crate) fn line_ok(text: &str, max: usize) -> Result<(), Wrong> {
    length(text, max)?;
    if text.chars().any(char::is_control) {
        return Err(not_one_line("one line"));
    }
    nothing_hidden(text)
}

/// A paragraph: up to [`TEXT_CHARS`] characters on up to [`TEXT_LINES`] lines, not
/// blank, nothing hidden.
pub(crate) fn paragraph_ok(text: &str) -> Result<(), Wrong> {
    length(text, TEXT_CHARS)?;
    let lines = text.split('\n').count();
    if lines > TEXT_LINES {
        return Err(Wrong::new(
            format!("at most {TEXT_LINES} lines"),
            format!("This has {lines} lines."),
            format!("Keep it to {TEXT_LINES}."),
        ));
    }
    if text.split('\n').any(has_hidden_characters) {
        return Err(hidden("nothing invisible (line breaks are fine)"));
    }
    Ok(())
}

fn length(text: &str, max: usize) -> Result<(), Wrong> {
    let rule = format!("1 to {max} characters");
    if text.trim().is_empty() {
        return Err(Wrong::new(
            &rule,
            "This is empty.",
            format!("Write {rule}."),
        ));
    }
    let chars = text.chars().count();
    if chars > max {
        return Err(Wrong::new(
            &rule,
            format!("This is {chars} characters long."),
            format!("Keep it to {max}."),
        ));
    }
    Ok(())
}

fn nothing_hidden(text: &str) -> Result<(), Wrong> {
    match has_hidden_characters(text) {
        true => Err(hidden("nothing invisible")),
        false => Ok(()),
    }
}

fn not_one_line(rule: &str) -> Wrong {
    Wrong::new(rule, "This isn't one line.", "Put it on one line.")
}

fn hidden(rule: &str) -> Wrong {
    Wrong::new(
        rule,
        "This holds characters nobody can see.",
        "Take them out.",
    )
}

/// What stands where a needed word had nothing in it.
pub(crate) const DASH: &str = "–";

/// What was done to a text so that it can be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mended {
    Hidden,
    /// Hidden, in a line of code or a log: there it's told, not taken out.
    WrittenOut,
    Empty,
    OneLine,
    TooLong,
    TooManyLines,
}

impl Mended {
    /// What was found, and what we did.
    pub(crate) fn said(self) -> (&'static str, &'static str) {
        match self {
            Mended::Hidden => ("This held characters nobody can see.", "We took them out."),
            Mended::WrittenOut => (
                "This held characters nobody can see.",
                "We wrote them out, like ‹U+202E›.",
            ),
            Mended::Empty => ("This was empty.", "We put a – there."),
            Mended::OneLine => ("This wasn't one line.", "We put it on one line."),
            Mended::TooLong => ("This was too long.", "We cut it."),
            Mended::TooManyLines => ("This had too many lines.", "We left out the last ones."),
        }
    }
}

/// `text` as one line of `max` characters at most, and what that took. Spaces at its ends go
/// without a word. Nothing may be left.
pub(crate) fn mend_line(text: &str, max: usize) -> (String, Vec<Mended>) {
    let mut done = Vec::new();
    let mut line = text.trim().to_owned();
    let breaks = |c: char| c.is_control() || breaks_a_line(c);
    if line.chars().any(breaks) {
        line = line.replace("\r\n", " ").replace(breaks, " ");
        line = line.trim().to_owned();
        done.push(Mended::OneLine);
    }
    take_out_hidden(&mut line, &mut done);
    line = line.trim().to_owned();
    cut(&mut line, max, &mut done);
    (line, done)
}

/// `text` as a paragraph that may be shown, and what that took.
pub(crate) fn mend_paragraph(text: &str) -> (String, Vec<Mended>) {
    let mut done = Vec::new();
    let mut lines: Vec<String> = (text.trim().replace("\r\n", "\n").split('\n'))
        .map(|line| line.replace(breaks_a_line, " "))
        .collect();
    for line in &mut lines {
        take_out_hidden(line, &mut done);
    }
    if lines.len() > TEXT_LINES {
        lines.truncate(TEXT_LINES);
        done.push(Mended::TooManyLines);
    }
    let mut text = lines.join("\n").trim().to_owned();
    cut(&mut text, TEXT_CHARS, &mut done);
    (text, done)
}

/// Hidden, and between words: gone without a space, it would join them.
fn breaks_a_line(c: char) -> bool {
    c.is_whitespace() && (c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn take_out_hidden(text: &mut String, done: &mut Vec<Mended>) {
    if has_hidden_characters(text) {
        *text = without_hidden_characters(text);
        if !done.contains(&Mended::Hidden) {
            done.push(Mended::Hidden);
        }
    }
}

fn cut(text: &mut String, max: usize, done: &mut Vec<Mended>) {
    if text.chars().count() > max {
        let kept: String = text.chars().take(max - 1).collect();
        // Cut through an emoji made of several, its joiner would be left hanging.
        *text = (kept.split('\n').map(without_hidden_characters))
            .collect::<Vec<_>>()
            .join("\n");
        text.truncate(text.trim_end().len());
        text.push('…');
        done.push(Mended::TooLong);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_mended_into_one_that_passes() {
        let (line, done) = mend_line("  Bo\u{200b}  ", 24);
        assert_eq!((line.as_str(), done), ("Bo", vec![Mended::Hidden]));
        let (line, done) = mend_line("two\nlines", 24);
        assert_eq!((line.as_str(), done), ("two lines", vec![Mended::OneLine]));
        let (line, done) = mend_line("abcdef", 4);
        assert_eq!((line.as_str(), done), ("abc…", vec![Mended::TooLong]));
        assert_eq!(mend_line("fine", 4), ("fine".to_owned(), Vec::new()));
        assert_eq!(mend_line("\u{feff}", 4).0, "");
    }

    /// Whatever breaks a line for whoever wrote it leaves a space, so words don't join.
    #[test]
    fn other_line_breaks_keep_words_apart() {
        for odd in ['\u{2028}', '\u{2029}', '\r', '\u{85}', '\u{b}', '\t'] {
            let (line, done) = mend_line(&format!("one{odd}two"), 24);
            assert_eq!((line.as_str(), done), ("one two", vec![Mended::OneLine]));
            let (text, done) = mend_paragraph(&format!("one{odd}two"));
            assert_eq!((text.as_str(), done), ("one two", Vec::new()), "{odd:?}");
        }
        assert_eq!(mend_paragraph("one\r\ntwo\r").0, "one\ntwo");
    }

    #[test]
    fn a_family_cut_in_half_leaves_no_joiner_behind() {
        let (line, _) = mend_line("ab👨\u{200d}👩\u{200d}👧cdef", 5);
        assert!(line_ok(&line, 5).is_ok(), "{line:?}");
    }

    #[test]
    fn a_paragraph_keeps_its_line_breaks() {
        let (text, done) = mend_paragraph("one\r\n\ttwo\u{202e}\n\nfour");
        assert_eq!(
            (text.as_str(), done),
            ("one\n two\n\nfour", vec![Mended::Hidden])
        );
        let (text, done) = mend_paragraph(&"line\n".repeat(12));
        assert_eq!(text.split('\n').count(), TEXT_LINES);
        assert_eq!(done, vec![Mended::TooManyLines]);
        let (text, _) = mend_paragraph(&"x".repeat(2_000));
        assert_eq!(text.chars().count(), TEXT_CHARS);
    }
}
