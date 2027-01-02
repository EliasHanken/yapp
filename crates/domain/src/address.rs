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

/// What the sentence puts after an address, and the quotes around one. A `_` is the address's
/// own unless it closes one before it ([`LowLines`]).
const MARKS: &str = ".,;:!?'*_~…’‘”“»«›‹";

/// Each address in `text`: its byte range, without the sentence's own marks after it. Not
/// one that's part of a word or of another address. Whether it's in code is the reader's to
/// know.
pub fn address_spans(text: &str) -> impl Iterator<Item = Range<usize>> {
    let closed = LazyCell::new(|| closed_brackets(text));
    let mut low_lines = LowLines::default();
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
            low_lines.read_to(text, at);
            let span = at..web_end(text, at, begins, &closed, &low_lines);
            low_lines.read = low_lines.read.max(span.end);
            from = span.end.max(at + begins.len());
            let address = &text[span.clone()];
            let whole = address.len() > begins.len() && (begins != WWW || has_a_site(address));
            whole.then_some(span)
        })
}

/// The runs of `_` that are open on a line, as far as it's been read. In code there are none.
#[derive(Default)]
struct LowLines {
    read: usize,
    /// How long each is, the last one opened at the end. Of several as long only one counts.
    open: Vec<usize>,
}

impl LowLines {
    /// Read on to `at`. Each part of the text is read once, and what's in an address isn't.
    fn read_to(&mut self, text: &str, at: usize) {
        let unread = |read| {
            text.get(read..at)
                .and_then(|t: &str| t.find(['_', '\n', '`']))
        };
        while let Some(next) = unread(self.read) {
            let start = self.read + next;
            let rest = &text[start..];
            let run = low_lines(rest);
            self.read = start + run.max(1);
            if let Some(inside) = rest.strip_prefix('`') {
                let code = inside.find(['`', '\n']).unwrap_or(0);
                if code > 0 && inside[code..].starts_with('`') {
                    self.read += code + 1;
                }
                continue;
            }
            if run == 0 {
                self.open.clear();
                continue;
            }
            let before = text[..start].chars().next_back();
            let after = text[self.read..].chars().next();
            let in_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            let at_space = |c: Option<char>| c.is_none_or(char::is_whitespace);
            let closes = !at_space(before) && !in_word(after) && self.close(run);
            let opens = !closes && !in_word(before) && !at_space(after);
            if opens && !self.open.contains(&run) {
                self.open.push(run);
            }
        }
        self.read = self.read.max(at);
    }

    /// Close what a `run` in the text closes, if it does any. One alone is italics, which only
    /// one alone closes there.
    fn close(&mut self, run: usize) -> bool {
        if let Some(same) = self.open.iter().rposition(|open| *open == run) {
            self.open.remove(same);
            return true;
        }
        let mut left = run;
        for at in (0..self.open.len()).rev() {
            let open = self.open[at];
            if open <= left && (open > 1 || left == 1) {
                self.open.remove(at);
                left -= open;
            }
        }
        left < run
    }

    /// How many of a `run` at an address's end are its own: a run is closed by one at least as
    /// long, and what's left of that is the address's.
    fn own(&self, run: usize) -> usize {
        if self.open.contains(&run) {
            return 0;
        }
        (self.open.iter().rev()).fold(run, |left, open| left.checked_sub(*open).unwrap_or(left))
    }
}

/// How many `_` `text` begins with.
fn low_lines(text: &str) -> usize {
    text.len() - text.trim_start_matches('_').len()
}

/// What `text` begins with, if that's a web address.
fn begins_web(text: &str) -> Option<&'static str> {
    (WEB.into_iter().chain([WWW])).find(|begins| text.starts_with(begins))
}

/// What a web address at `at` begins with, if one may start there.
fn starts_web(text: &str, at: usize) -> Option<&'static str> {
    let begins = begins_web(&text[at..])?;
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

/// Where the web address at `at`, which starts with `begins`, ends: before a space or a sign no
/// address has, before a bracket that isn't closed or opened in it (`…/Rust_(language)` is
/// whole, in brackets of the sentence's too), at a comma before the next address, and before
/// the marks of the sentence, with the `_` that close what `before` has open.
fn web_end(
    text: &str,
    at: usize,
    begins: &str,
    closed: &HashMap<usize, usize>,
    before: &LowLines,
) -> usize {
    let mut end = at + begins.len();
    let mut in_host = true;
    while let Some(c) = text[end..].chars().next() {
        in_host &= !"/?#".contains(c);
        end = match c {
            _ if ends_an_address(c) => break,
            ',' if begins_web(&text[end + 1..]).is_some() => break,
            ',' | '\'' | '’' if in_host => break,
            ')' | ']' | '}' => break,
            '(' | '[' | '{' => match closed.get(&end) {
                Some(close) => close + 1,
                None => break,
            },
            _ => end + c.len_utf8(),
        };
    }
    let kept = at + text[at..end].trim_end_matches(|c| MARKS.contains(c)).len();
    // No host ends in one.
    match in_host {
        true => kept,
        false => kept + before.own(low_lines(&text[kept..end])),
    }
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

    // `_name@example.com_` is in italics, and more of them are closed by as many.
    let around = low_lines(&text[start..at]);
    if around <= low_lines(&text[end..]) {
        start += around;
    }
    // Markup between the two isn't seen, and a full stop alone is the sentence's.
    let mut after = text[end..]
        .trim_start_matches(|c| ".-*_~`[".contains(c))
        .chars();
    let goes_on = match after.next() {
        Some(':') => (after.next()).is_some_and(|c| c.is_alphanumeric() || "/~".contains(c)),
        Some(c) => reads_on(c),
        None => false,
    };
    let before = text[..start].trim_end_matches(|c| ".-+*_~`".contains(c));
    let mut back = before.chars().rev();
    let glued = match back.next() {
        Some(':') => !before.ends_with("mailto:"),
        Some('\'') => back.next().is_some_and(char::is_alphanumeric),
        // The end of `[a](address)` isn't seen either.
        Some(c) => reads_on(c) || "!#$&=?^)".contains(c),
        None => false,
    };
    let is_mail = start < at && !text[start..].starts_with('.') && is_mail_site(site);
    (is_mail && !glued && !goes_on).then_some(start..end)
}

/// Whether a mail address reads on with `c` beside it, so that what was found is only a part:
/// anything but a space, a mark of the sentence or a plain sign.
fn reads_on(c: char) -> bool {
    let is_plain = c.is_ascii() || c.is_whitespace() || MARKS.contains(c);
    c.is_alphanumeric() || "%@/\\".contains(c) || is_hidden_char(c) || !is_plain
}

/// Endings of files that are written like a mail address: `icon@2x.png`, `npm@next.js`.
const FILES: [&str; 14] = [
    "css", "exe", "gif", "html", "jpeg", "jpg", "js", "json", "pdf", "png", "svg", "ts", "txt",
    "webp",
];

/// Whether mail could go to `site`: names between full stops, the last in letters. Not a
/// file's name, nor a version as in `tool@1.2.3`.
fn is_mail_site(site: &str) -> bool {
    let Some((names, last)) = site.rsplit_once('.') else {
        return false;
    };
    let a_name = |name: &str| !name.is_empty() && !name.starts_with('-') && !name.ends_with('-');
    names.split('.').all(a_name)
        && last.len() > 1
        && last.chars().all(|c| c.is_ascii_alphabetic())
        && !FILES.iter().any(|file| last.eq_ignore_ascii_case(file))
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
        assert_eq!(found("me@post.example.py"), ["me@post.example.py"]);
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

    /// One in 64 YouTube links ends so.
    #[test]
    fn a_low_line_at_the_end_is_the_addresss_unless_it_closes_italics() {
        for address in [
            "https://youtu.be/dQw4w9WgXc_",
            "https://youtu.be/dQw4w9WgX__",
            "www.a.example/watch?v=a_b_",
            "https://a.example/#_",
        ] {
            for (before, after) in [
                ("", ""),
                ("see ", "."),
                ("(", ")"),
                ("**", "**"),
                ("_", "_"),
                ("_see ", "_, yes"),
                ("**_", "_**"),
                ("___", ""),
                ("___so ", ""),
                ("_see ", "_ __"),
                ("_a__ ", "_"),
                ("`_a` ", ""),
                ("_`a_ ` ", "_"),
                ("a ` _b ", "_"),
                ("`https://b.example` _`a` ", "_"),
                ("_so_ ", ""),
                ("_so\n", ""),
                ("snake_case _ a_ ", ""),
                ("_https://b.example/_x_ ", ""),
                ("_https://b.example/_x and ", "_"),
                ("https://b.example/_x ", ""),
            ] {
                let text = format!("{before}{address}{after}");
                assert_eq!(found(&text).last(), Some(&address), "{text}");
            }
        }
        let host = "https://a.example";
        assert_eq!(found("https://a.example_"), [host], "no host ends so");
    }

    /// Two or more around an address are somebody's habit, and it's the address they mean.
    #[test]
    fn a_run_of_low_lines_is_closed_by_one_as_long_or_longer() {
        let address = "https://a.example/x";
        for (text, left) in [
            ("__{}__", ""),
            ("__{}__, yes", ""),
            ("__see {}__", ""),
            ("___{}___", ""),
            ("**__{}__**", ""),
            ("__**{}**__", ""),
            ("_so __{}__ then_", ""),
            ("_so __{}___", ""),
            ("__so _{}___", ""),
            ("__so _{}__", ""),
            ("_so_ __{}__", ""),
            ("__a_ {}__", ""),
            // What's longer than what opened it has some of the address's own.
            ("__{}___", "_"),
            ("_{}__", "_"),
            // Shorter, or with nothing open, it's all the address's.
            ("__{}_", "_"),
            ("___{}__", "__"),
            ("{}__", "__"),
            ("__so__ {}__", "__"),
            ("__so___ {}__", "__"),
            ("__so\n{}__", "__"),
            ("`__so` {}__", "__"),
            ("so__ {}__", "__"),
            ("so __ {}__", "__"),
            ("a__b {}__", "__"),
        ] {
            let text = text.replace("{}", address);
            assert_eq!(found(&text), [format!("{address}{left}")], "{text}");
        }
        for whole in [
            "https://a.example/__init__.py",
            "https://a.example/a__b",
            "https://a.example/?__a__=1",
        ] {
            for text in [
                whole.to_owned(),
                format!("__{whole}__"),
                format!("_{whole}_"),
            ] {
                assert_eq!(found(&text), [whole], "{text}");
            }
        }
        // The other marks at its end are never its own.
        for mark in ["*", "**", "***", "~", "~~"] {
            let text = format!("{mark}{address}{mark}");
            assert_eq!(found(&text), [address], "{text}");
        }
    }

    #[test]
    fn low_lines_around_a_mail_address_are_not_its_name() {
        let address = "me@good.example";
        for around in ["_", "__", "___"] {
            let text = format!("{around}{address}{around}");
            assert_eq!(found(&text), [address], "{text}");
        }
        assert_eq!(found("__me@good.example"), ["__me@good.example"]);
        assert_eq!(found("__me@good.example_"), ["__me@good.example"]);
        assert_eq!(found("_me@good.example__"), [address]);
        assert_eq!(found("__a__b@good.example__"), ["a__b@good.example"]);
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
    fn a_comma_or_an_apostrophe_can_end_an_address() {
        let two = "https://a.example/x,https://b.example/y,www.c.example";
        assert_eq!(found(two), two.split(',').collect::<Vec<_>>());
        for text in [
            "https://a.example's page",
            "https://a.example’s page",
            "https://a.example,evil",
        ] {
            assert_eq!(found(text), ["https://a.example"], "{text}");
        }
        let inside = "https://a.example/it's,so?x=1,2";
        assert_eq!(found(inside), [inside]);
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
            "photo@large.PNG",
            "npm@next.js",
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
            "me@github.co\u{34f}m",
            "me@github.co\u{fe0f}m",
            "me@github.co**m**",
            "me@github.co*m*",
            "me@github.co_m_",
            "me@github.co~~m~~",
            "me@github.co`m`",
            "me@github.co[m](x)",
            "me@github.co**\u{34f}m**",
            "me@bank.co.ук",
            "me@bank.co-ук",
            "me@bank.co.**uk**",
            "me@bank.co․uk",
            "me@bank.co。uk",
            "me@bank.co．uk",
            "me@bank.co‑uk",
            "me@bank.co%2euk",
            "x\u{200b}me@good.example",
            "ola\u{34f}nordmann@bank.co",
            "ola·nordmann@bank.co",
            "**ola**nordmann@bank.co",
            "ola-**nordmann@bank.co**",
            "`ola`nordmann@bank.co",
            "[ola](x)nordmann@bank.co",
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
        for (piece, text) in [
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
            "_a https://a.b/_ ",
            "__a https://a.b/__ ",
            "__a ___b ____c https://a.b/_ ",
            "`",
            "``_",
            "_`a https://a.b/_ ",
        ]
        .map(|piece| (piece, piece.repeat(400_000 / piece.len())))
        .into_iter()
        .chain([("longer and longer", {
            let open: String = (1..600).map(|n| "_".repeat(n) + "a ").collect();
            open + &"https://a.b/_ ".repeat(15_000)
        })]) {
            let began = Instant::now();
            address_spans(&text).for_each(drop);
            // Some hundredths of a second. Looking at the rest again for each would take minutes.
            let took = began.elapsed();
            assert!(took < Duration::from_secs(3), "{piece:?}: {took:?}");
        }
    }
}
