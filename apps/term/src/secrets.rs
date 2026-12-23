//! Finds what looks like a key in a line of text: few, well-known shapes that hardly
//! anything else has. It makes a leak rarer, not impossible: other shapes, short passwords
//! and secrets printed bit by bit are not found.
//!
//! Most shapes are known by how they begin, and are hidden from there on however short they
//! still are. So while a key is typed or printed, viewers see that beginning (`ghp_`,
//! `MY_TOKEN=`) and nothing after it. The exceptions, where a beginning alone means little:
//! up to three characters after `ASIA`, nine after `npm_` and twelve after `hf_`; after `://name:` up to five digits, which are mostly
//! a port, and what begins like a place to fill in, until an `@` comes; and a line that is
//! one long word, until it is long.

use std::ops::Range;

/// How a token begins, and how many characters after that make it one.
const TOKENS: [(&str, usize); 32] = [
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
    // Anthropic and OpenAI
    ("sk-ant-", 1),
    ("sk-proj-", 1),
    ("sk-svcacct-", 1),
    ("sk-admin-", 1),
    // GitLab
    ("glpat-", 1),
    // npm and Hugging Face. Names begin so too, which are of shorter words:
    // `npm_config_cache`, `hf_hub_download`
    ("npm_", 10),
    ("hf_", 13),
    // JWT: the beginning of any JSON object in base64
    ("eyJ", 1),
    // AWS
    ("AKIA", 1),
    ("ASIA", 4),
];

/// Ends of names whose values are secret, however these are written: `MY_TOKEN`,
/// `authToken`, `client-secret`.
const NAMES: [&str; 5] = ["password", "passwd", "passphrase", "secret", "token"];

/// What makes a name that ends in `key` one of them. In capitals any will do: `MY_KEY`.
const KEYS: [&str; 12] = [
    "access",
    "account",
    "api",
    "auth",
    "client",
    "encryption",
    "master",
    "private",
    "secret",
    "session",
    "shared",
    "signing",
];

/// What may stand before a name at the beginning of a line that sets it.
const SETS: [&str; 3] = ["export ", "declare -x ", "typeset -x "];

/// What programs have where a value would be, besides [numbers' types](is_code).
const WORDS: [&str; 17] = [
    "any",
    "bool",
    "boolean",
    "bytes",
    "char",
    "false",
    "nil",
    "none",
    "null",
    "number",
    "optional",
    "required",
    "str",
    "string",
    "text",
    "true",
    "undefined",
];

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
    /// It may have [borders](is_border), which end what stands before them.
    pub borders: bool,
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
///
/// The time this takes grows with the line and not faster, whatever is on it.
pub fn find(line: &Line<'_>, found: &mut Vec<Range<usize>>) -> Option<Header> {
    let mut header = None;
    let mut from = 0;
    if line.goes_on {
        from = in_token(line.text, 0);
        found.push(0..from);
    }
    // What stands between two borders is a line of its own.
    while from < line.text.len() {
        let mut rest = line.text[from..].iter();
        let border = if line.borders {
            rest.position(|c| is_border(*c))
        } else {
            None
        };
        let end = border.map_or(line.text.len(), |n| from + n);
        let mut part = Part {
            text: &line.text[..end],
            begins: (from > 0 || line.begins).then(|| past_number(line.text, from)),
            full: line.full,
            word: 0,
            address: (0, None),
        };
        header = part.find(from, found).or(header);
        from = end + 1;
    }
    found.retain(|range| !range.is_empty());
    header
}

/// Lines between panes and beside line numbers.
pub fn is_border(c: char) -> bool {
    matches!(
        c,
        '\u{2502}'
            | '\u{2503}'
            | '\u{2506}'
            | '\u{2507}'
            | '\u{250a}'
            | '\u{250b}'
            | '\u{251c}'
            | '\u{2524}'
            | '\u{253c}'
            | '\u{254e}'
            | '\u{254f}'
            | '\u{2551}'
            | '\u{258f}'
            | '\u{2595}'
    )
}

/// A line, or what of it stands between two borders, up to its end.
struct Part<'a> {
    text: &'a [char],
    /// Where its first word begins, after a line number or a sign of `diff`; none if that is
    /// further up.
    begins: Option<usize>,
    full: &'a [usize],
    /// Where the word ends that was read last, and the same for an address with its last
    /// `@`: many names in one word would read it as often otherwise.
    word: usize,
    address: (usize, Option<usize>),
}

impl Part<'_> {
    fn find(&mut self, from: usize, found: &mut Vec<Range<usize>>) -> Option<Header> {
        let text = self.text;
        let first = self.begins.unwrap_or(from);
        if let Some(word) = lone_word(text, first) {
            found.push(word);
            return None;
        }
        if let Some(begins) = &mut self.begins {
            let set = SETS.iter().find(|set| starts(text, first, set));
            *begins = past(text, first + set.map_or(0, |set| set.len()), ' ');
        }
        let mut header = None;
        let mut at = from;
        while at < text.len() {
            let hides = match text[at] {
                'g' | 'x' | 's' | 'r' | 'w' | 'e' | 'n' | 'h' | 'A' => token(text, at),
                '=' => self.value(at),
                ':' => self.password(at).or_else(|| self.value(at)),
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
        header
    }

    /// See [`word_end`].
    fn word_end(&mut self, from: usize) -> usize {
        if from >= self.word {
            self.word = word_end(self.text, from);
        }
        self.word
    }

    /// The value of a secret name, at the `=` or `:` after that.
    ///
    /// A name in capitals is one of the environment's, and whatever follows it is hidden.
    /// Others are in programs too: there, what [looks like one](is_code) isn't.
    fn value(&mut self, at: usize) -> Option<Range<usize>> {
        let text = self.text;
        let mut end = back(text, at, |c| c == ' ');
        if end > 0 && matches!(text[end - 1], '"' | '\'') {
            end -= 1;
            end -= usize::from(end > 0 && text[end - 1] == '\\');
        }
        let begin = back(text, end, |c| {
            c.is_ascii_alphanumeric() || c == '_' || c == '-'
        });
        let begin = past(text, begin, '-').min(end);
        let name = &text[begin..end];
        let capitals = !name.iter().any(char::is_ascii_lowercase);
        if !is_secret(name, capitals) || (!capitals && text.get(at + 1) == Some(&text[at])) {
            return None;
        }
        let skip = |c: &&char| matches!(**c, ' ' | '=' | ':');
        let after = |from: usize| from + text[from..].iter().take_while(skip).count();
        let mut from = after(at);
        if text.get(from) == Some(&'>') {
            from = past(text, from + 1, ' ');
        }
        if text[at] == ':' {
            from = past_type(text, from).unwrap_or(from);
        }
        if from >= text.len() {
            return None;
        }
        // Alone at the beginning of a line; or in `a=b`, a word on its own.
        let path = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
        let in_path = begin > 0 && text[begin - 1] == '.';
        let first = self.begins
            == Some(if in_path {
                back(text, begin, path)
            } else {
                begin
            });
        let close = from == at + 1;

        if matches!(text[from], '"' | '\'' | '`') {
            let ends = |i: &usize| text[*i] == text[from] && text[*i - 1] != '\\';
            let to = (from + 1..text.len()).find(ends);
            let inside = &text[from + 1..to.unwrap_or(text.len())];
            // `token: '}'` in what a compiler says.
            let sign = !inside.iter().any(|c| c.is_alphanumeric());
            if !capitals && (to.is_some() && inside.is_empty() || !first && !close && sign) {
                return None;
            }
            return Some(from..to.map_or(text.len(), |to| to + 1));
        }

        let to = self.word_end(from);
        let word = &text[from..to];
        if !capitals && is_code(word) {
            return None;
        }
        if !capitals {
            let closed = without_closing(word);
            if closed < word.len() {
                return Some(from..from + closed);
            }
            let prose = word.iter().all(|c| c.is_alphabetic() || ".!?".contains(*c));
            if prose && !first && !close {
                return None;
            }
        }
        if !first {
            return Some(from..to);
        }
        // As `env` and `.env` files have it: the value may hold spaces.
        let row = self.full.iter().find(|full| **full > from);
        let row = row.map_or(text.len(), |row| (*row).min(text.len()));
        Some(from..to.max(back(text, row, |c| c == ' ')))
    }

    /// The password in `scheme://name:password@host`, at the first colon: up to the last `@`
    /// of the address, and hidden without one too, which comes last.
    fn password(&mut self, at: usize) -> Option<Range<usize>> {
        let text = self.text;
        if !starts(text, at, "://") || at == 0 || !text[at - 1].is_ascii_alphanumeric() {
            return None;
        }
        let ends = |c: &char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>');
        let name = at + 3;
        if name >= self.address.0 {
            let end = text[name..].iter().position(ends);
            let end = end.map_or(text.len(), |n| name + n);
            let last = (name..end).rev().find(|i| text[*i] == '@');
            self.address = (end, last);
        }
        let (end, last) = self.address;
        let stops = |c: &char| matches!(c, ':' | '/' | '[' | '(' | '?' | '#');
        let colon = name + text[name..end].iter().position(stops)?;
        if text[colon] != ':' {
            return None;
        }
        let from = colon + 1;
        let rest = &text[from..end];
        let digits = rest
            .iter()
            .take(6)
            .take_while(|c| c.is_ascii_digit())
            .count();
        let after = rest.get(digits);
        let may_be_port = (1..=5).contains(&digits);
        let Some(last) = last.filter(|last| *last > colon) else {
            // Nothing says yet that it isn't a port, a place to fill in, or the name of a
            // server after `name@`.
            let on = |c: &char| c.is_ascii_alphanumeric() || "%_-!~+*&$".contains(*c);
            let other = matches!(rest.first(), None | Some('/' | '$' | '{' | '*'))
                || (may_be_port && !after.is_some_and(on))
                || text[name..colon].contains(&'@');
            return (!other).then_some(from..end);
        };
        // `http://localhost:4873/@scope/name`
        let port = may_be_port && matches!(after, None | Some('/' | '?' | '#'));
        (!port).then_some(from..last)
    }
}

/// Where the word at `from` ends: at a blank that has no backslash before it.
fn word_end(text: &[char], from: usize) -> usize {
    let blank = |i: &usize| text[*i] == ' ' && text[*i - 1] != '\\';
    (from + 1..text.len()).find(blank).unwrap_or(text.len())
}

/// Where the value begins in `name: Type = value`, if there is a type at `from`.
fn past_type(text: &[char], mut from: usize) -> Option<usize> {
    for _ in 0..4 {
        let word = text.get(from..word_end(text, from))?;
        if !is_code(word) || without_closing(word) < word.len() && !word.ends_with(&[']']) {
            return None;
        }
        from = past(text, from + word.len(), ' ');
        if text.get(from) == Some(&'=') {
            return Some(past(text, from + 1, ' '));
        }
    }
    None
}

fn starts(text: &[char], at: usize, with: &str) -> bool {
    let mut rest = text[at..].iter();
    with.chars().all(|c| rest.next() == Some(&c))
}

/// Where `word` begins if `text` ends with it, in small letters or capitals, and with `_` or
/// `-` anywhere in it.
fn ends(text: &[char], word: &str) -> Option<usize> {
    word.chars().rev().try_fold(text.len(), |at, letter| {
        let at = text[..at].iter().rposition(|c| !matches!(c, '_' | '-'))?;
        (text[at].to_ascii_lowercase() == letter).then_some(at)
    })
}

/// The first place from `from` on that isn't `c`.
fn past(text: &[char], from: usize, c: char) -> usize {
    from + text[from.min(text.len())..]
        .iter()
        .take_while(|t| **t == c)
        .count()
}

/// The beginning of what `is`, up to `to`.
fn back(text: &[char], to: usize, is: impl Fn(char) -> bool) -> usize {
    to - text[..to].iter().rev().take_while(|c| is(**c)).count()
}

/// Where the first word of a line begins, after its number and the sign of a `diff`.
fn past_number(text: &[char], from: usize) -> usize {
    let signs = |c: &&char| matches!(**c, ' ' | '+' | '-');
    let skip = |from: usize| from + text[from..].iter().take_while(signs).count();
    // The header of a private key begins with some.
    if starts(text, past(text, from, ' '), "-----") {
        return past(text, from, ' ');
    }
    let from = skip(from);
    let digits = text[from..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    if digits > 0 && text.get(from + digits) == Some(&' ') {
        skip(from + digits)
    } else {
        from
    }
}

fn is_secret(name: &[char], capitals: bool) -> bool {
    if NAMES.iter().any(|word| ends(name, word).is_some()) {
        return true;
    }
    let Some(key) = ends(name, "key") else {
        return false;
    };
    (capitals && key > 0 && name[key - 1] == '_')
        || KEYS.iter().any(|word| ends(&name[..key], word).is_some())
}

/// The length of a word without what closes something around it.
fn without_closing(word: &[char]) -> usize {
    back(word, word.len(), |c| {
        matches!(c, ',' | ';' | ')' | ']' | '}' | '{' | '|')
    })
}

/// Whether a word is what a program has for a value, and not one: a type, a call, a name
/// that says what it holds, a place to fill in.
fn is_code(word: &[char]) -> bool {
    let length = without_closing(word);
    let closed = length < word.len();
    let begin = word[..length]
        .iter()
        .take_while(|c| matches!(c, '&' | '*'))
        .count();
    let core = &word[begin..length];
    let is_name = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.');
    match core {
        _ if !core.iter().any(char::is_ascii_alphanumeric) => return true,
        ['\'' | '<', ..] | ['$', '{' | '(', ..] | ['{', '{', ..] => return true,
        ['{' | '[' | '(', ..] if closed => return true,
        ['%', rest @ ..] if rest.len() == 1 => return true,
        ['$', rest @ ..] if rest.iter().all(|c| c.is_ascii_uppercase() || *c == '_') => {
            return true;
        }
        _ => {}
    }
    let core = &core[usize::from(core[0] == '$')..];
    let is = |other: &str| {
        core.len() == other.len()
            && core
                .iter()
                .zip(other.chars())
                .all(|(a, b)| a.eq_ignore_ascii_case(&b))
    };
    let number =
        matches!(core, ['i' | 'u' | 'f', '8' | '1' | '3' | '6', rest @ ..] if rest.len() < 3);
    if number || WORDS.iter().any(|word| is(word)) {
        return true;
    }
    let name = core.iter().take_while(|c| is_name(c)).count();
    if name > 0 && !core[0].is_ascii_digit() {
        match core[name..] {
            ['(' | '[' | '<', ..] | [':', ':', ..] | ['!', '(', ..] => {
                let end = word
                    .iter()
                    .rfind(|c| !matches!(c, ',' | ';' | '?' | '{' | '|'));
                let path = core[name] == ':' && !core.iter().any(char::is_ascii_digit);
                return path || matches!(end, Some(')' | ']' | '>'));
            }
            [] => {}
            _ => return false,
        }
        if closed && !core.iter().any(char::is_ascii_digit) {
            return true;
        }
        // `self.x`, `next_token`, `userPassword`; but not `mypassword`.
        return starts(core, 0, "self.")
            || starts(core, 0, "this.")
            || NAMES.iter().chain(&["key"]).any(|word| {
                ends(core, word).is_some_and(|at| {
                    at == 0
                        || !core[at - 1].is_ascii_alphanumeric()
                        || core[at].is_ascii_uppercase() && core[at - 1].is_ascii_lowercase()
                })
            });
    }
    false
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
    let second = *text.get(at + 1)?;
    let may = |begin: &str| {
        let begin = begin.as_bytes();
        char::from(begin[1]) == second && char::from(begin[0]) == text[at]
    };
    let (begin, least) = TOKENS
        .iter()
        .find(|(begin, _)| may(begin) && starts(text, at, begin))?;
    let body = at + begin.len();
    let is = |c: &char| match text[at] {
        'A' => c.is_ascii_uppercase() || c.is_ascii_digit(),
        'n' | 'h' => c.is_ascii_alphanumeric(),
        _ => c.is_ascii_alphanumeric() || *c == '_' || *c == '-',
    };
    let has = text[body..].iter().take(*least).filter(|c| is(c)).count();
    (has == *least).then(|| at..in_token(text, body))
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
    let is_private = (kind..end).any(|i| starts(text, i, "PRIVATE KEY"));
    if !is_private || !starts(text, end, "-----") {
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
    let border = |c: &&char| !is_border(**c) && **c != '|';
    let mut rest = text[to..].iter().take_while(border);
    let alone = !rest.any(|c| c.is_alphanumeric());
    (from < to && alone).then_some(from..to)
}

/// Of how many characters of base64 a word is long.
const LONG: usize = 40;

/// Appends the long words of base64, which in a terminal that showed a private key hardly
/// are anything else: a hash has no capitals.
pub fn long_words(text: &[char], found: &mut Vec<Range<usize>>) {
    let mut from = 0;
    while from < text.len() {
        let to = from + base64(&text[from..]);
        let word = &text[from..to];
        if word.len() >= LONG
            && word.iter().any(char::is_ascii_uppercase)
            && word.iter().any(char::is_ascii_lowercase)
            && word.iter().any(char::is_ascii_digit)
        {
            found.push(from..to);
        }
        from = to + 1;
    }
}

/// How many characters of base64 `text` begins with.
fn base64(text: &[char]) -> usize {
    let is = |c: &&char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    text.iter().take_while(is).count()
}

/// The word at `from`, if it is all of a line and looks as if by chance: a path has more
/// slashes, and a name goes on longer in small letters.
fn lone_word(text: &[char], from: usize) -> Option<Range<usize>> {
    let to = from + base64(text.get(from..)?);
    let word = &text[from..to];
    if word.len() < LONG || text[to..].iter().any(|c| *c != ' ') {
        return None;
    }
    let kind = |c: char| {
        (
            c.is_ascii_lowercase(),
            c.is_ascii_uppercase(),
            c.is_ascii_digit(),
        )
    };
    let count = |is: fn(&char) -> bool| word.iter().filter(|c| is(c)).count();
    let changes = || word.windows(2).filter(|w| kind(w[0]) != kind(w[1])).count();
    let mixed = count(char::is_ascii_digit) >= 2
        && count(char::is_ascii_uppercase) >= 2
        && count(char::is_ascii_lowercase) >= 2
        && count(|c| *c == '/') * 10 <= word.len()
        && changes() * 20 >= word.len() * 9;
    mixed.then_some(from..to)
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
            borders: true,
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
            (
                "Authorization: Bearer sk~-ant-api03-a_B",
                "Authorization: Bearer #",
            ),
            ("sk~-proj-a1 sk~-svcacct-b2 sk~-admin-c3", "# # #"),
            ("gl~pat-a1_B-2", "#"),
            (
                "//npm.example/:_auth=np~m_a1B2c3D4e5",
                "//npm.example/:_auth=#",
            ),
            ("np~m_a1B2c3D4e5 h~f_aBcDeFgHiJkLm", "# #"),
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
            ("https:~//me:a@b@db/c@d", "https://me:#@d"),
            ("db:~//me:$a@db x@y", "db://me:#@db x@y"),
            ("db:~//me:{a}@db", "db://me:#@db"),
            ("db:~//me:*a/@db", "db://me:#@db"),
            ("db:~//me:/a@db", "db://me:#@db"),
            ("db:~//me:12.34@db", "db://me:#@db"),
            (
                "smtp:~//me@mail.example:pw@host:25",
                "smtp://me@mail.example:#@host:25",
            ),
        ] {
            assert_eq!(seen(&text.replace('~', "")), expected, "{text}");
        }
        let inline = format!("\"-----BEGIN {}-----\\nMIIab\\n+/=\"", "PRIVATE KEY");
        let expected = format!("\"-----BEGIN {}-----#\"", "PRIVATE KEY");
        assert_eq!(seen(&inline), expected);
        let words = format!(
            "-----BEGIN {0}----- MIIab +/= -----END {0}-----",
            "PRIVATE KEY"
        );
        let expected = format!("-----BEGIN {0}-----#-----END {0}-----", "PRIVATE KEY");
        assert_eq!(seen(&words), expected);
    }

    #[test]
    fn names_are_found_however_they_are_written() {
        for (text, expected) in [
            (
                "aws_secret_access_key = ab/c+d",
                "aws_secret_access_key = #",
            ),
            ("aws_session_token=ab", "aws_session_token=#"),
            (
                "  \"SecretAccessKey\": \"ab\",",
                "  \"SecretAccessKey\": #,",
            ),
            ("  \"SessionToken\": \"ab\"", "  \"SessionToken\": #"),
            ("clientSecret: ab", "clientSecret: #"),
            ("  client-secret: \"ab\"", "  client-secret: #"),
            ("private_key: ab", "private_key: #"),
            ("APIKey = ab", "APIKey = #"),
            ("api_key='ab'", "api_key=#"),
            ("- name: x, authToken: 'ab'", "- name: x, authToken: #"),
            ("password: hunter", "password: #"),
            ("db.password=hunter", "db.password=#"),
            ("spring.mail.password = hunter", "spring.mail.password = #"),
            ("PGPASSWORD=ab psql", "PGPASSWORD=#"),
            ("TOKEN=ab", "TOKEN=#"),
            ("Secret: ab", "Secret: #"),
            ("let api_key = \"ab\";", "let api_key = #;"),
            (
                "const A_KEY: &'static str = \"ab\";",
                "const A_KEY: &'static str = #;",
            ),
            (
                "$ tool --client-secret=ab -v",
                "$ tool --client-secret=# -v",
            ),
            ("GET /x?access_token=ab&y=1", "GET /x?access_token=#"),
            ("Your password: ab12cd34", "Your password: #"),
            ("   3 \u{2502} api_key: ab", "   3 \u{2502} api_key: #"),
            (
                "ls \u{2502} api_key: ab \u{2502} x",
                "ls \u{2502} api_key: # \u{2502} x",
            ),
            // An open bracket alone doesn't make it a program's.
            ("DB_PASSWORD: ab(cd9", "DB_PASSWORD: #"),
            ("db_password: ab(cd9", "db_password: #"),
            ("db_password: ab::cd9", "db_password: #"),
            ("db_password = ab<cd9 x", "db_password = #"),
            // Names in capitals are hardly a program's variables.
            ("DB_PASSWORD: ab::cd", "DB_PASSWORD: #"),
            ("DB_PASSWORD: ab(cd)", "DB_PASSWORD: #"),
            ("DB_PASSWORD: secret", "DB_PASSWORD: #"),
            // No plain word any more.
            ("password: strong", "password: #"),
        ] {
            assert_eq!(seen(text), expected, "{text}");
        }
    }

    #[test]
    fn a_line_that_is_one_long_word_of_base64_is_hidden() {
        let word = "Qz7Rw2Xk9Tv4Bn6Hm3Jd8Lf5Pg1Ys0Cu4AeWab+/";
        assert_eq!(seen(word), "#");
        assert_eq!(seen(&format!(" 12 \u{2502} {word}==")), " 12 \u{2502} #");
        for text in [
            &word[1..],
            &format!("x {word}"),
            &"0123456789abcdef".repeat(4),
            "/Users/me/Development/thing2/src/main/deep/er",
            "aVeryLongNameThatSomeoneGaveToAFunctionInTheirCode2",
        ] {
            assert_eq!(seen(text), text);
        }
    }

    #[test]
    fn what_looks_a_little_like_one_is_left_alone() {
        for text in [
            "let token = self.next_token();",
            "let token = next_token;",
            "    token: String,",
            "fn f(secret: &[u8]) and |token: &str| {",
            "fn f(token: &str, channel: ChannelId) -> bool {",
            "getpass(prompt='Password: ')",
            "    password: password,",
            "  password: string",
            "api_key: Option<String>,",
            "let token = cli.token()?;",
            "    token: auth::Token,",
            "token = tokens[i]",
            "if token == \"x\" {",
            "token::spawn(token)",
            "f(password=password, token=None)",
            "password = os.environ.get(\"X\")",
            "secret = null",
            "tokens: 3, max_tokens=4",
            "foreign_key = id2, sort_key: a1",
            "The password: whatever you like",
            "primaryKey: 'id'",
            "monkey: ab, hotkey=ab",
            "http://localhost:4873/@scope/name http://host:80/a@b",
            "ssh://git@host.example:22/a.git",
            "gh pr view; ghp_ alone",
            "task_test_one risk_live_two",
            "KeyJson and heyJude",
            "ASIAN MAKIAGE ASIA",
            "npm_config_cache=/x npm_lifecycle_event npm_package_name=y",
            "hf_hub_download(x) hf_transfer hf_tokenizer",
            "risk-ant-hill task-proj-one sk-learn glpat- alone",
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

    /// How often it is wrong about the files in `YAPP_CODE`, which should hold no keys.
    #[test]
    #[ignore = "a count, to be read by a person"]
    fn how_much_it_hides_of_ordinary_files() {
        fn read(path: &std::path::Path, files: &mut Vec<String>) {
            for entry in std::fs::read_dir(path).unwrap().flatten() {
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    read(&entry.path(), files);
                } else if kind.is_file()
                    && let Ok(text) = std::fs::read_to_string(entry.path())
                {
                    files.push(text);
                }
            }
        }
        let mut files = Vec::new();
        read(std::env::var("YAPP_CODE").unwrap().as_ref(), &mut files);
        let (mut lines, mut hidden) = (0, 0);
        for line in files.iter().flat_map(|text| text.lines()) {
            lines += 1;
            let line: String = line.chars().take(400).collect();
            let seen = seen(line.replace('\t', " ").trim_end());
            if seen.matches('#').count() > line.matches('#').count() {
                hidden += 1;
                println!("{seen}");
            }
        }
        println!("{hidden} of {lines} lines");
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
            borders: true,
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
