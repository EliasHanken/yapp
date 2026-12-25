//! Lines of a log. They're data, written by whatever ran there and often by strangers
//! through it: never instructions, neither to a page nor to an AI.

use std::borrow::Cow;

use anyhow::Result;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _};

use crate::state::Id;

/// Instead of what [`Line::shown`] hides.
const HIDDEN: &str = "hidden";
/// What comes before `=` or `:` where a secret often follows, in small letters.
const SECRETS: [&str; 6] = ["password", "passwd", "secret", "token", "api_key", "apikey"];

/// The end of a log, the oldest line first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Log {
    /// The log's name on its machine ([`crate::state::Program::logs`]).
    pub id: Id,
    pub lines: Vec<Line>,
}

/// One line of a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// When it was written, if the machine says so.
    pub at: Option<OffsetDateTime>,
    /// What the program wrote, untouched: colours, control characters and all. Only for
    /// something that knows what to do with those; for a page, [`Self::shown`].
    pub raw: String,
}

impl Line {
    /// `2026-12-25T20:41:07Z what was written`.
    pub(crate) fn read(bytes: &[u8]) -> Line {
        let line = String::from_utf8_lossy(bytes);
        let line = line.strip_suffix('\n').unwrap_or(&line);
        let at = |at| OffsetDateTime::parse(at, &Rfc3339).ok();
        match line
            .split_once(' ')
            .and_then(|(a, raw)| Some((at(a)?, raw)))
        {
            Some((at, raw)) => Line {
                at: Some(at),
                raw: raw.to_owned(),
            },
            None => Line {
                at: None,
                raw: line.to_owned(),
            },
        }
    }

    /// The words alone: without colours, without anything that moves the cursor, turns the
    /// text around or can't be seen, and of a line that wrote over itself only the end.
    pub fn plain(&self) -> String {
        let text = without_escapes(&self.raw);
        let text = text.trim_end_matches('\r');
        let text = text.rsplit('\r').next().unwrap_or_default();
        let shows = |c: &char| !c.is_control() && !unseen(*c);
        text.replace('\t', "    ").chars().filter(shows).collect()
    }

    /// [`Self::plain`] for people to read: at most `most` characters, and without the secrets
    /// and addresses we recognise. It will miss some, so not everyone should see a log.
    pub fn shown(&self, most: usize) -> String {
        let text = without_secrets(&self.plain());
        match text.char_indices().nth(most) {
            Some(_) => {
                let kept = text.chars().take(most.saturating_sub(1));
                kept.chain(['…']).collect()
            }
            None => text,
        }
    }
}

/// `text` without what a terminal would act on: `ESC [ … letter`, `ESC ] … BEL`, `ESC x`.
fn without_escapes(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        match c {
            '\u{1b}' => match rest.next() {
                Some('[') => skip_numbers(&mut rest),
                Some(']' | 'P' | 'X' | '^' | '_') => skip_text(&mut rest),
                _ => {}
            },
            // The same in one character.
            '\u{9b}' => skip_numbers(&mut rest),
            '\u{9d}' | '\u{90}' => skip_text(&mut rest),
            c => kept.push(c),
        }
    }
    kept
}

/// Up to the letter that says what the numbers are for.
fn skip_numbers(rest: &mut std::str::Chars<'_>) {
    rest.find(|c| ('\u{40}'..='\u{7e}').contains(c));
}

/// Up to the end of a text meant for the terminal, a title or a link. Without an end, it's
/// the rest of the line.
fn skip_text(rest: &mut std::str::Chars<'_>) {
    while let Some(c) = rest.next() {
        match c {
            '\u{7}' | '\u{9c}' => return,
            '\u{1b}' => {
                rest.next();
                return;
            }
            _ => {}
        }
    }
}

/// Marks that show nothing themselves, and can turn the text around or hide in it.
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// `text` with what looks like a secret or the address of a computer hidden.
fn without_secrets(text: &str) -> String {
    let hide = |word| match hidden(word) {
        Some(hidden) => Cow::Owned(hidden),
        None => Cow::Borrowed(word),
    };
    let words = text.split(' ').scan(false, |hide_next, word| {
        let secret = std::mem::take(hide_next) && !word.is_empty();
        // "password: hunter2", in two words.
        *hide_next = is_secrets_name(word.trim_end_matches([':', '=']))
            && word.ends_with([':', '='])
            || word.eq_ignore_ascii_case("bearer");
        Some(match secret {
            true => Cow::Borrowed(HIDDEN),
            false => hide(word),
        })
    });
    words.collect::<Vec<_>>().join(" ")
}

/// `word` with its secret or address hidden, if it has one.
fn hidden(word: &str) -> Option<String> {
    if let Some((name, value)) = word.split_once(['=', ':'])
        && !value.is_empty()
        && is_secrets_name(name)
    {
        let sign = &word[name.len()..=name.len()];
        return Some(format!("{name}{sign}{HIDDEN}"));
    }
    // The part between brackets and the like: `Mira[/192.0.2.7:5132]`.
    let part_of = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == ':';
    let host = word.split(|c| !part_of(c)).find_map(address)?;
    Some(word.replacen(host, HIDDEN, 1))
}

/// The address `part` is, without the port and the full stop behind it.
fn address(part: &str) -> Option<&str> {
    let part = part.trim_end_matches(['.', ':']);
    let host = match part.rsplit_once(':') {
        Some((host, _)) if host.contains('.') => host,
        _ => part,
    };
    host.parse::<std::net::IpAddr>().ok().map(|_| host)
}

fn is_secrets_name(name: &str) -> bool {
    let name = name.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let name = name.to_ascii_lowercase().replace('-', "_");
    SECRETS.iter().any(|secret| name.ends_with(secret))
}

/// The next line of `from`, its end included, and at most `longest` bytes of it; `None` at
/// the end.
pub(crate) async fn read_line(
    from: &mut (impl AsyncBufRead + Unpin),
    longest: usize,
) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let more = from.fill_buf().await?;
        if more.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let end = more.iter().position(|byte| *byte == b'\n');
        let part = &more[..end.map_or(more.len(), |end| end + 1)];
        let (read, room) = (part.len(), longest - line.len());
        line.extend_from_slice(&part[..read.min(room)]);
        from.consume(read);
        if end.is_some() {
            return Ok(Some(line));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn wrote(raw: &str) -> Line {
        Line::read(format!("2026-12-25T20:41:07Z {raw}\n").as_bytes())
    }

    #[test]
    fn a_line_keeps_what_was_written() {
        let line = wrote("\u{1b}[32mready\u{1b}[0m  now ");
        assert!(line.at.is_some());
        assert_eq!(line.raw, "\u{1b}[32mready\u{1b}[0m  now ");
        assert_eq!(line.plain(), "ready  now ");
        // Without a time of ours, all of it is theirs.
        let bare = Line::read(b"no time here\n");
        assert_eq!((bare.at, bare.raw.as_str()), (None, "no time here"));
        assert_eq!(Line::read(b"\xff\n").raw, "\u{fffd}");
    }

    #[test]
    fn nothing_that_acts_on_a_terminal_or_a_reader_is_left() {
        for (raw, plain) in [
            ("a\u{1b}[2J\u{1b}[1;1Hb", "ab"),
            ("a\u{1b}]0;a title\u{7}b", "ab"),
            (
                "a\u{1b}]8;;https://a.example\u{1b}\\link\u{1b}]8;;\u{1b}\\b",
                "alinkb",
            ),
            ("a\u{9b}31mb", "ab"),
            ("a\u{1b}]no end", "a"),
            ("a\u{1b}", "a"),
            ("10 %\r60 %\rdone\r", "done"),
            ("a\u{202e}b\u{200b}c\u{0}d", "abcd"),
            ("a\tb", "a    b"),
        ] {
            assert_eq!(wrote(raw).plain(), plain, "{raw:?}");
        }
    }

    #[test]
    fn secrets_and_addresses_are_hidden_where_they_are_recognised() {
        for (raw, shown) in [
            ("MAIL_PASSWORD=made-up", "MAIL_PASSWORD=hidden"),
            ("x-api-key:made-up rest", "x-api-key:hidden rest"),
            ("password: made-up rest", "password: hidden rest"),
            (
                "Authorization: Bearer made-up",
                "Authorization: Bearer hidden",
            ),
            (
                "Mira logged in from 192.0.2.7",
                "Mira logged in from hidden",
            ),
            ("Mira[/192.0.2.7:5132] is in", "Mira[/hidden:5132] is in"),
            ("from [2001:db8::1], 192.0.2.7.", "from [hidden], hidden."),
            // Not everything with a sign in it.
            (
                "at 20:41:07, 5.1 is live: yes",
                "at 20:41:07, 5.1 is live: yes",
            ),
            ("no password given", "no password given"),
            ("in std::env::d::e", "in std::env::d::e"),
        ] {
            assert_eq!(wrote(raw).shown(100), shown);
        }
        // Not to be got around with a colour in the middle.
        assert_eq!(
            wrote("pass\u{1b}[0mword=made-up").shown(100),
            "password=hidden"
        );
    }

    #[test]
    fn a_long_line_is_cut_and_says_so() {
        assert_eq!(wrote("ääääää").shown(4), "äää…");
        assert_eq!(wrote("ääää").shown(4), "ääää");
    }

    #[tokio::test]
    async fn a_line_without_an_end_takes_only_so_much() {
        let mut from = &b"12345678\nab\nlast"[..];
        let mut lines = Vec::new();
        while let Some(line) = read_line(&mut from, 4).await.unwrap() {
            lines.push(String::from_utf8(line).unwrap());
        }
        assert_eq!(lines, ["1234", "ab\n", "last"]);
    }
}
