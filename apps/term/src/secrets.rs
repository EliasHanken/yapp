//! Finds what looks like a key in a line of text: few, well-known shapes that hardly
//! anything else has. It makes a leak rarer, not impossible: other shapes, short passwords
//! and secrets printed bit by bit are not found.
//!
//! Every shape is known by how it begins, and is hidden from there on however short it still
//! is. So while a key is typed or printed, viewers see that beginning (`ghp_`, `MY_TOKEN=`)
//! and nothing after it. The exceptions, where a beginning alone means little: up to three
//! characters after `ASIA`, and up to five digits after `://name:`, which are mostly a port.

use std::ops::Range;

/// How a token begins, and how many characters after that make it one.
const TOKENS: [(&str, usize); 25] = [
    // GitHub
    ("ghp_", 1),
    ("gho_", 1),
    ("ghu_", 1),
    ("ghs_", 1),
    ("ghr_", 1),
    ("github_pat_", 1),
    // Slack
    ("xoxa-", 1),
    ("xoxb-", 1),
    ("xoxc-", 1),
    ("xoxd-", 1),
    ("xoxe-", 1),
    ("xoxe.", 1),
    ("xoxo-", 1),
    ("xoxp-", 1),
    ("xoxr-", 1),
    ("xoxs-", 1),
    ("xapp-1-", 1),
    // Stripe
    ("sk_live_", 1),
    ("sk_test_", 1),
    ("rk_live_", 1),
    ("rk_test_", 1),
    ("whsec_", 1),
    // JWT: the beginning of any JSON object in base64
    ("eyJ", 1),
    // AWS
    ("AKIA", 1),
    ("ASIA", 4),
];

/// Ends of names whose values are secret.
const NAMES: [&str; 4] = ["_TOKEN", "_SECRET", "_KEY", "PASSWORD"];

/// What may stand before a name at the beginning of a line that sets it and nothing else.
const SETS: [&str; 4] = ["", "export", "declare -x", "typeset -x"];

/// Lines as a person reads them: wrapped ones joined.
pub struct Line<'a> {
    pub text: &'a [char],
    /// It begins here, and not in rows above that aren't in `text`.
    pub begins: bool,
    /// The character before `text` belongs to a hidden key.
    pub goes_on: bool,
    /// Where a row was full and the next went on, without the terminal saying that it's the
    /// same line: programs that draw the whole screen wrap by themselves.
    pub full: &'a [usize],
}

/// The first or the last line of a private key, with the column at which the lines after or
/// before it have theirs of the key: under it, as line numbers or a border may stand before
/// each, or at the left if it's in quotes or a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Header {
    Begin(usize),
    End(usize),
}

/// Appends what of `line` is to be hidden, from left to right. Returns the last header of a
/// private key in it; what the lines around that have of the key, [`key_line`] knows.
pub fn find(line: &Line<'_>, found: &mut Vec<Range<usize>>) -> Option<Header> {
    let text = line.text;
    let mut header = None;
    let mut at = 0;
    if line.goes_on {
        at = in_token(text, 0);
        found.push(0..at);
    }
    while at < text.len() {
        let hides = match text[at] {
            'g' | 'x' | 's' | 'r' | 'w' | 'e' | 'A' => token(text, at),
            '=' => value(line, at),
            ':' => password(text, at).or_else(|| value(line, at)),
            '-' => {
                let here = private_key(text, at);
                header = here.map(|(header, _)| header).or(header);
                match here {
                    // All on one line: line breaks became spaces, or `\n`.
                    Some((Header::Begin(_), from)) => {
                        let ends = |i: &usize| {
                            matches!(text[*i], '"' | '\'' | '`') || starts(text, *i, "-----")
                        };
                        let end = (from..text.len()).find(ends);
                        Some(from..end.unwrap_or(text.len()))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        match hides {
            Some(range) => {
                at = range.end.max(at + 1);
                found.push(range);
            }
            None => at += 1,
        }
    }
    found.retain(|range| !range.is_empty());
    header
}

fn starts(text: &[char], at: usize, with: &str) -> bool {
    let mut rest = text[at..].iter();
    with.chars().all(|c| rest.next() == Some(&c))
}

/// Where the characters end that keys and base64 are made of; a backslash too, for a line
/// break that is written `\n`.
fn in_token(text: &[char], from: usize) -> usize {
    from + text[from..].iter().take_while(|c| is_token(**c)).count()
}

/// See [`in_token`].
pub fn is_token(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '/' | '=' | '-' | '%' | '\\')
}

fn token(text: &[char], at: usize) -> Option<Range<usize>> {
    if at > 0 && (text[at - 1].is_ascii_alphanumeric() || text[at - 1] == '_') {
        return None;
    }
    let (begin, least) = TOKENS.iter().find(|(begin, _)| starts(text, at, begin))?;
    let body = at + begin.len();
    let is = |c: &char| match text[at] {
        'A' => c.is_ascii_uppercase() || c.is_ascii_digit(),
        _ => c.is_ascii_alphanumeric() || *c == '_' || *c == '-',
    };
    let has = text[body..].iter().take(*least).filter(|c| is(c)).count();
    (has == *least).then(|| at..in_token(text, body))
}

/// The value of a secret name, at the `=` or `:` after that.
fn value(line: &Line<'_>, at: usize) -> Option<Range<usize>> {
    let text = line.text;
    let back = |from: usize, is: &dyn Fn(char) -> bool| {
        from - text[..from].iter().rev().take_while(|c| is(**c)).count()
    };
    let mut end = back(at, &|c| c == ' ');
    if end > 0 && matches!(text[end - 1], '"' | '\'') {
        end -= 1;
    }
    let begin = back(end, &|c| {
        c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'
    });
    let name = &text[begin..end];
    let secret = NAMES
        .iter()
        .any(|n| name.len() >= n.len() && starts(name, name.len() - n.len(), n));
    if !secret {
        return None;
    }
    let skip = |c: &&char| matches!(**c, ' ' | '=' | ':');
    let from = at + text[at..].iter().take_while(skip).count();
    let quote = text.get(from).filter(|c| matches!(c, '"' | '\'' | '`'));
    let rest = text[from..].iter().enumerate();
    let escaped = |i: usize| i > 0 && text[from + i - 1] == '\\';
    let to = if let Some(quote) = quote {
        rest.skip(1)
            .find(|(i, c)| *c == quote && !escaped(*i))
            .map_or(text.len(), |(i, _)| from + i + 1)
    } else {
        let mut words = rest.skip_while(|(i, c)| **c != ' ' || escaped(*i));
        let word = words.next().map_or(text.len(), |(i, _)| from + i);
        let before: String = text[..begin].iter().collect();
        let before = before.trim_matches(|c| c == ' ' || c == '+' || c == '-');
        if line.begins && SETS.contains(&before) {
            // As `env` and `.env` files have it: the value may hold spaces.
            let row = line.full.iter().find(|full| **full > from);
            word.max(row.copied().unwrap_or(text.len()))
        } else {
            word
        }
    };
    Some(from..to)
}

/// The password in `scheme://name:password@host`, at the first colon. Hidden without the
/// `@` too, which comes last.
fn password(text: &[char], at: usize) -> Option<Range<usize>> {
    if !starts(text, at, "://") || at == 0 || !text[at - 1].is_ascii_alphanumeric() {
        return None;
    }
    let ends = |c: &char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>');
    let name = at + 3;
    let colon = name
        + text[name..]
            .iter()
            .position(|c| ends(c) || matches!(c, ':' | '/' | '@' | '[' | '(' | '?' | '#'))?;
    if text[colon] != ':' {
        return None;
    }
    let from = colon + 1;
    let stop = text[from..].iter().position(ends);
    let rest = &text[from..stop.map_or(text.len(), |n| from + n)];
    // Where the server's name would end if this were a port, or a place to fill in.
    if matches!(rest.first(), None | Some('/' | '$' | '{' | '*')) {
        return None;
    }
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let port = |after: Option<&char>| {
        !after.is_some_and(|c| c.is_ascii_alphanumeric() || "@%_-!~+*&$".contains(*c))
    };
    if (1..=5).contains(&digits) && port(rest.get(digits)) {
        return None;
    }
    let host = rest.iter().position(|c| matches!(c, '/' | '?' | '#'));
    let length = rest[..host.unwrap_or(rest.len())]
        .iter()
        .rposition(|c| *c == '@')
        .or_else(|| rest.iter().position(|c| *c == '@'))
        .unwrap_or(rest.len());
    Some(from..from + length)
}

/// `-----BEGIN … PRIVATE KEY-----` or the same with `END`, if it begins at `at`, and where
/// that ends.
fn private_key(text: &[char], at: usize) -> Option<(Header, usize)> {
    let begins = starts(text, at, "-----BEGIN ");
    if !begins && !starts(text, at, "-----END ") {
        return None;
    }
    let kind = at + if begins { 11 } else { 9 };
    let is = |c: &&char| c.is_ascii_uppercase() || c.is_ascii_digit() || **c == ' ';
    let end = kind + text[kind..].iter().take(40).take_while(is).count();
    let words: String = text[kind..end].iter().collect();
    if !words.contains("PRIVATE KEY") || !starts(text, end, "-----") {
        return None;
    }
    let column = match at.checked_sub(1).map(|before| text[before]) {
        None | Some('"' | '\'' | '`' | '=') => 0,
        Some(_) => at,
    };
    let header = if begins {
        Header::Begin(column)
    } else {
        Header::End(column)
    };
    Some((header, end + 5))
}

/// What a line in a private key has of it: one word of base64 from `column` on.
pub fn key_line(text: &[char], column: usize) -> Option<Range<usize>> {
    if column >= text.len() || (column > 0 && text[column - 1].is_alphanumeric()) {
        return None;
    }
    let before = |c: &&char| match c {
        ' ' => true,
        ':' | '|' | '\u{2502}' | '+' | '-' => column > 0,
        _ => false,
    };
    let from = column + text[column..].iter().take_while(before).count();
    let is = |c: &&char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    let to = from + text[from..].iter().take_while(is).count();
    let alone = !text[to..].iter().any(|c| c.is_alphanumeric());
    (from < to && alone).then_some(from..to)
}

/// Appends the long words of base64, which in a terminal that showed a private key hardly
/// are anything else: a hash has no capitals.
pub fn long_words(text: &[char], found: &mut Vec<Range<usize>>) {
    let is = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    let mut from = 0;
    while from < text.len() {
        let to = from + text[from..].iter().take_while(|c| is(c)).count();
        let word = &text[from..to];
        if word.len() >= 40
            && word.iter().any(char::is_ascii_uppercase)
            && word.iter().any(char::is_ascii_lowercase)
            && word.iter().any(char::is_ascii_digit)
        {
            found.push(from..to);
        }
        from = to + 1;
    }
}

/// Whether a line may stand between the header of a private key and the key.
pub fn is_between(text: &[char]) -> bool {
    text.iter().all(|c| *c == ' ')
        || ["Proc-Type: ", "DEK-Info: "]
            .iter()
            .any(|name| text.windows(name.len()).any(|w| starts(w, 0, name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` with a `#` for everything hidden in one piece.
    fn seen(text: &str) -> String {
        let text: Vec<char> = text.chars().collect();
        let mut found = Vec::new();
        let line = Line {
            text: &text,
            begins: true,
            goes_on: false,
            full: &[],
        };
        let _ = find(&line, &mut found);
        let mut out = String::new();
        let mut at = 0;
        for range in found {
            out.extend(&text[at..range.start]);
            out.push('#');
            at = range.end;
        }
        out.extend(&text[at..]);
        out
    }

    #[test]
    fn keys_are_found() {
        // `~` parts each made-up key, so that nothing that looks for keys finds one here.
        for (text, expected) in [
            ("token gh~p_a1B2c3, then", "token #, then"),
            ("(github~_pat_11AA_bb)", "(#)"),
            ("xox~b-12-34-ab", "#"),
            ("xapp~-1-A01-22-ff", "#"),
            ("sk~_live_a1 rk~_test_b2 whs~ec_c3", "# # #"),
            ("Bearer ey~J0.eyJ1.s-_g", "Bearer #"),
            ("id AK~IAQ", "id #"),
            ("id AS~IAQWER", "id #"),
            ("$ MY_TOKEN=abc ls", "$ MY_TOKEN=# ls"),
            ("$ X_KEY='a b' ls", "$ X_KEY=# ls"),
            ("$ X_KEY=a\\ b ls", "$ X_KEY=# ls"),
            ("AWS_SECRET_ACCESS_KEY=ab/c+d", "AWS_SECRET_ACCESS_KEY=#"),
            ("DB_PASSWORD=correct horse", "DB_PASSWORD=#"),
            ("export PGPASSWORD=correct horse", "export PGPASSWORD=#"),
            ("+API_SECRET=x", "+API_SECRET=#"),
            (
                r#"{"API_KEY": "a\"b", "n": 1}"#,
                r#"{"API_KEY": #, "n": 1}"#,
            ),
            ("  API_KEY: abc", "  API_KEY: #"),
            ("API_KEY := abc", "API_KEY := #"),
            ("postgres:~//me:pw@db/x", "postgres://me:#@db/x"),
            ("redis:~//:pw@db", "redis://:#@db"),
            ("https:~//me:12ab", "https://me:#"),
            ("https:~//me:8080@db", "https://me:#@db"),
            ("https:~//me:123456", "https://me:#"),
            ("https:~//me:a/b@db/c", "https://me:#@db/c"),
            ("https:~//me:a@b@db/c@d", "https://me:#@db/c@d"),
        ] {
            assert_eq!(seen(&text.replace('~', "")), expected, "{text}");
        }
        let inline = format!("\"-----BEGIN {}-----\\nMIIab\\n+/=\"", "PRIVATE KEY");
        assert_eq!(seen(&inline), "\"-----BEGIN PRIVATE KEY-----#\"");
        let words = format!(
            "-----BEGIN {0}----- MIIab +/= -----END {0}-----",
            "PRIVATE KEY"
        );
        let expected = "-----BEGIN PRIVATE KEY-----#-----END PRIVATE KEY-----";
        assert_eq!(seen(&words), expected);
    }

    #[test]
    fn what_looks_a_little_like_one_is_left_alone() {
        for text in [
            "gh pr view; ghp_ alone",
            "task_test_one risk_live_two",
            "KeyJson and heyJude",
            "ASIAN MAKIAGE ASIA",
            "xoxo, x",
            "MY_TOKEN= ",
            "primary_key: true, password: String",
            "THE KEY: under the mat",
            "KEYS=3 TOKENS=4",
            "http://localhost:3000/a:b@c",
            "http://localhost:5173",
            "listening on http://127.0.0.1:8080, ready",
            "http://[::1]:3000/",
            "http://host:$PORT/ http://host:{port}",
            "ssh://git@github.com:org/repo.git git@github.com:org/repo.git",
            "https://a.example/x?y=z:w@v",
            "std::sync::Arc a::b //: x",
            "-----BEGIN CERTIFICATE-----",
            "-----BEGIN PUBLIC KEY-----",
            "----------------------------------------",
        ] {
            assert_eq!(seen(text), text);
        }
    }

    #[test]
    fn a_full_row_ends_a_value_with_spaces_but_not_a_key() {
        let text: Vec<char> = "A_KEY=one twothree four".chars().collect();
        let mut found = Vec::new();
        let mut line = Line {
            text: &text,
            begins: true,
            goes_on: false,
            full: &[13],
        };
        let _ = find(&line, &mut found);
        assert_eq!(found[..], [Range { start: 6, end: 13 }]);
        found.clear();
        line.text = &text[15..];
        line.goes_on = true;
        let _ = find(&line, &mut found);
        assert_eq!(
            found[..],
            [Range { start: 0, end: 3 }],
            "the rest of a word that was hidden"
        );
    }
}
