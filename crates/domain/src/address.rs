//! Web and mail addresses as people write them in a text: `https://…`, `http://…`,
//! `www.example.com` and `name@example.com`. The app makes links of them and the server
//! looks for cards behind them, by this one rule of where an address starts and ends.
//!
//! It says where one is, not that it's safe to open: an address with a user part or a
//! hidden character is found whole, so that nobody takes its harmless half for a link.

use std::cell::LazyCell;
use std::collections::HashMap;
use std::ops::Range;

use crate::text::is_hidden_char;

const WEB: [&str; 2] = ["https://", "http://"];
const WWW: &str = "www.";

/// Each address in `text`: its byte range, without the sentence's own marks after it. Not
/// one that's part of a word or of another address. Whether it's in code is the reader's to
/// know.
pub fn address_spans(text: &str) -> impl Iterator<Item = Range<usize>> {
    let closed = LazyCell::new(|| closed_brackets(text));
    let mut from = 0;
    text.match_indices(['h', 'w', '@'])
        .filter_map(move |(at, first)| {
            if at < from {
                return None;
            }
            if first == "@" {
                let span = mail(text, from, at)?;
                from = span.end;
                return Some(span);
            }
            let begins = starts_web(text, at)?;
            // What was looked at isn't looked at again, also when it's no address: a text full
            // of beginnings costs no more than a plain one.
            let span = at..web_end(text, at, &closed);
            from = span.end.max(at + begins.len());
            let address = &text[span.clone()];
            let whole = address.len() > begins.len() && (begins != WWW || has_a_site(address));
            whole.then_some(span)
        })
}

/// What a web address at `at` begins with, if one may start there.
fn starts_web(text: &str, at: usize) -> Option<&'static str> {
    let rest = &text[at..];
    let begins = (WEB.into_iter().chain([WWW])).find(|begins| rest.starts_with(begins))?;
    let glued = text[..at].chars().next_back().is_some_and(|c| {
        c.is_alphanumeric() || "/=?&%#@\\".contains(c) || (begins == WWW && ".-".contains(c))
    });
    (!glued).then_some(begins)
}

/// Whether `address`, from its `www.` on, has a name with an ending: `www.example.com`.
fn has_a_site(address: &str) -> bool {
    let host = address.split(['/', '?', '#', ':']).next();
    let names = host.unwrap_or_default().split('.');
    names.clone().count() > 2 && names.into_iter().all(|name| !name.is_empty())
}

/// Where the web address at `at` ends: before a space or a sign no address has, or a bracket
/// that isn't closed or opened in it (`…/Rust_(language)` is whole, in brackets of the
/// sentence's too), and before the marks of the sentence.
fn web_end(text: &str, at: usize, closed: &HashMap<usize, usize>) -> usize {
    let mut end = at;
    while let Some(c) = text[end..].chars().next() {
        end = match c {
            _ if ends_an_address(c) => break,
            ')' | ']' | '}' => break,
            '(' | '[' | '{' => match closed.get(&end) {
                Some(close) => close + 1,
                None => break,
            },
            _ => end + c.len_utf8(),
        };
    }
    let marks = |c: char| ".,;:!?'*_~…’‘”“»«›‹".contains(c);
    at + text[at..end].trim_end_matches(marks).len()
}

fn ends_an_address(c: char) -> bool {
    c.is_whitespace() || "<>\"`|".contains(c)
}

/// Where each bracket that's closed before an address would end is closed.
fn closed_brackets(text: &str) -> HashMap<usize, usize> {
    let mut closed = HashMap::new();
    let mut open: Vec<(usize, char)> = Vec::new();
    for (at, c) in text.char_indices() {
        match c {
            '(' => open.push((at, ')')),
            '[' => open.push((at, ']')),
            '{' => open.push((at, '}')),
            ')' | ']' | '}' => {
                if let Some((start, _)) = open.pop_if(|(_, closes)| *closes == c) {
                    closed.insert(start, at);
                }
            }
            _ if ends_an_address(c) => open.clear(),
            _ => {}
        }
    }
    closed
}

/// The mail address around the `@` at `at`, starting no earlier than `from`. Plain letters
/// only: one with others, or something hidden beside it, isn't found at all.
fn mail(text: &str, from: usize, at: usize) -> Option<Range<usize>> {
    let of_name = |c: char| c.is_ascii_alphanumeric() || "._+-".contains(c);
    let name = &text[from..at];
    let mut start = at - (name.len() - name.trim_end_matches(of_name).len());
    let of_site = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
    let rest = &text[at + 1..];
    let site = &rest[..rest.len() - rest.trim_start_matches(of_site).len()];
    let site = site.trim_end_matches(['.', '-']);
    let end = at + 1 + site.len();

    let mut after = text[end..].chars();
    let next = after.next();
    // `_name@example.com_` is in italics.
    if next == Some('_') && text[start..].starts_with('_') {
        start += 1;
    }
    let goes_on = match next {
        Some(':') => after
            .next()
            .is_some_and(|c| c.is_alphanumeric() || "/~".contains(c)),
        Some('_') => after.next().is_some_and(char::is_alphanumeric),
        Some(c) => c.is_alphanumeric() || "@/\\".contains(c) || is_hidden_char(c),
        None => false,
    };
    let before = &text[..start];
    let mut back = before.chars().rev();
    let glued = match back.next() {
        Some(':') => !before.ends_with("mailto:"),
        Some('\'') => back.next().is_some_and(char::is_alphanumeric),
        Some(c) => c.is_alphanumeric() || "!#$%&/=?^@\\".contains(c) || is_hidden_char(c),
        None => false,
    };
    let is_mail = start < at && !text[start..].starts_with('.') && is_mail_site(site);
    (is_mail && !glued && !goes_on).then_some(start..end)
}

/// Whether mail could go to `site`: names between full stops, the last in letters. Not the
/// `2x.png` of a picture's `icon@2x.png`, nor a version as in `tool@1.2.3`.
fn is_mail_site(site: &str) -> bool {
    let Some((names, last)) = site.rsplit_once('.') else {
        return false;
    };
    let a_name = |name: &str| !name.is_empty() && !name.starts_with('-') && !name.ends_with('-');
    names.split('.').all(a_name)
        && last.len() > 1
        && last.chars().all(|c| c.is_ascii_alphabetic())
        && !["1x", "2x", "3x"].contains(&names)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn found(text: &str) -> Vec<&str> {
        address_spans(text).map(|span| &text[span]).collect()
    }

    #[test]
    fn web_and_mail_addresses_are_found_where_they_stand() {
        assert_eq!(
            found("see https://a.example/x?y=1&z#w, http://b.example:8080 or www.c.example/d"),
            [
                "https://a.example/x?y=1&z#w",
                "http://b.example:8080",
                "www.c.example/d"
            ]
        );
        assert_eq!(
            found("ask ola.nordmann+x@post.example.com or mailto:a@b.example"),
            ["ola.nordmann+x@post.example.com", "a@b.example"]
        );
        assert_eq!(found("http://[::1]:8080/x"), ["http://[::1]:8080/x"]);
        assert_eq!(found("é https://a.example/æøå"), ["https://a.example/æøå"]);
    }

    #[test]
    fn the_marks_of_the_sentence_arent_the_addresss() {
        for address in ["https://a.example/b", "www.a.example", "me@a.example"] {
            for (before, after) in [
                ("", "."),
                ("", ","),
                ("", "?!"),
                ("", "…"),
                ("", ": yes"),
                ("(", ")"),
                ("(see ", ")."),
                ("[", "]"),
                ("{", "}"),
                ("<", ">"),
                ("\"", "\","),
                ("'", "'"),
                ("«", "»."),
                ("“", "”"),
                ("**", "**"),
                ("_", "_"),
                ("*", "*."),
                ("|", "|"),
            ] {
                let text = format!("{before}{address}{after}");
                assert_eq!(found(&text), [address], "{text}");
            }
        }
    }

    #[test]
    fn brackets_that_belong_to_the_address_stay() {
        let page = "https://a.example/Rust_(language)";
        for text in [
            page.to_owned(),
            format!("({page})"),
            format!("({page})."),
            format!("[it]({page})"),
        ] {
            assert_eq!(found(&text), [page], "{text}");
        }
        assert_eq!(found("https://a.example(the docs)"), ["https://a.example"]);
        assert_eq!(
            found("(https://a.example)(https://b.example)"),
            ["https://a.example", "https://b.example"]
        );
    }

    #[test]
    fn whats_only_like_an_address_isnt_one() {
        for text in [
            "@ola",
            "hi @ola.nordmann, #123",
            "main.rs",
            "e.g. this",
            "1.2.3",
            "The end.Next one",
            "a.example",
            "https://",
            "https://.",
            "http:/a.example",
            "xhttps://a.example",
            "www.",
            "www.example",
            "www..example.com",
            "awww.that.is",
            "my.www.a.example",
            "a@b",
            "@ola@social.example",
            "tool@1.2.3",
            "icon@2x.png",
            "git@a.example:acme/app",
            "ftp://me@a.example",
            "me:secret@a.example",
            "me@a.example/x",
            "me@a..example",
        ] {
            assert_eq!(found(text), [] as [&str; 0], "{text}");
        }
    }

    /// Half of one would read as the whole and go somewhere else.
    #[test]
    fn an_address_is_found_whole_or_not_at_all() {
        for whole in [
            "https://good.example@evil.example",
            "https://good.example\\@evil.example",
            "https://good.example\u{200b}.evil.example",
            "www.good.example@evil.example",
        ] {
            assert_eq!(found(whole), [whole], "{whole:?}");
        }
        for not in [
            "me@good.example\u{200b}.evil.example",
            "me@good.example@evil.example",
            "me@good.exampleж",
            "x\u{200b}me@good.example",
            "åse@good.example",
            "o'neil@good.example",
        ] {
            assert_eq!(found(not), [] as [&str; 0], "{not:?}");
        }
    }

    #[test]
    fn an_address_in_another_is_that_ones() {
        let whole = "https://a.example/https://b.example?to=www.c.example&me@d.example";
        assert_eq!(found(whole), [whole]);
    }

    #[test]
    fn a_text_full_of_marks_costs_no_more_than_a_plain_one() {
        for piece in [
            ".",
            "(",
            ")",
            "[(",
            "/",
            "@",
            "a@",
            "a@a.",
            "-@",
            "h",
            "www.",
            "www..-",
            "http://",
            ",http://",
            ":www.",
            "https://a(-",
            "https://a.b/(",
            "(https://a.b)",
            "_",
        ] {
            let text = piece.repeat(400_000 / piece.len());
            let began = Instant::now();
            address_spans(&text).for_each(drop);
            // Some hundredths of a second. Looking at the rest again for each would take minutes.
            let took = began.elapsed();
            assert!(took < Duration::from_secs(3), "{piece:?}: {took:?}");
        }
    }
}
