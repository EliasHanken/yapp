//! Words of the AI's, made fit to stand beside ours. Whoever plants words in a file can have the AI
//! write anything, so what makes a line look like the program's is taken out: labels with a colon,
//! ticks, and what formats.

use std::path::Path;

use serde::{Deserialize, Serialize};
use yapp_domain::without_hidden_characters;

use crate::tokens;

const LEFT_OUT: &str = "(left out, as it looked like a password or key)";
/// What our own lines begin with or are made of.
const SIGNS: &str = "✓✔☑✅🗸√✗✘✕✖❌❎☒○◯●•·…⋯";
/// These format, quote, or hide where a link leads.
const FORMATS: &str = "`*~|<>[]\\";
/// Whatever could be read as the colon of a label.
const COLONS: &str = ":：∶ː꞉﹕︓⁚˸";
/// Files that end like this are the work, and not the result.
const FILES: [&str; 24] = [
    "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "md", "toml", "json", "yaml", "yml", "html",
    "css", "sh", "go", "java", "kt", "swift", "cpp", "txt", "lock", "sql", "rb",
];

/// Cleaned and cut. Only the ways here make one, or our own file with a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theirs(String);

impl Theirs {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// As one line of at most `most` characters, or nothing if nothing is left. Code between ticks stays
    /// as it is.
    pub fn line(text: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
        let mut said = Said::default();
        let text = without_secrets(text, secrets);
        said.words(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        said.cut(most)
    }

    /// The same, where a file is named only if it's in the agent's folder.
    pub fn place(text: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
        Theirs::line(
            &in_the_folder(&without_secrets(text, secrets)),
            most,
            secrets,
        )
    }

    /// The same without any code: for a title.
    pub fn plain_line(text: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
        let text = in_the_folder(&without_secrets(text, secrets));
        let text = clean(&text);
        Said {
            text,
            codes: vec![],
        }
        .cut(most)
    }

    /// With its lines, `- ` for a list, and blocks of code as they are.
    pub fn text(text: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
        let mut said = Said::default();
        let text = without_secrets(text, secrets);
        let mut lines = text.lines();
        // The line before ends with a colon.
        let mut leads_on = false;
        while let Some(line) = lines.next() {
            let line = line.trim();
            let points = ["- ", "* ", "• "];
            let point = points.iter().find_map(|point| line.strip_prefix(point));
            let empty = said.text.is_empty() || said.text.ends_with("\n\n");
            if let Some((fence, language)) = opens(point.unwrap_or(line)) {
                // One that's never closed goes to the end.
                let body = lines.by_ref().take_while(|line| !closes(line, fence));
                let body = body.map(|line| code(line).trim_end().to_owned());
                let body = body.collect::<Vec<_>>().join("\n");
                if !body.trim().is_empty() {
                    if leads_on {
                        said.leads_to_a_block();
                    }
                    said.block(language, &body);
                    said.text.push('\n');
                }
                continue;
            }
            let before = said.text.len();
            if point.is_some() {
                said.text.push_str("- ");
            }
            let begins = said.text.len();
            said.words(line);
            leads_on = line.ends_with(':') || line.is_empty() && leads_on;
            if said.text.len() == begins {
                said.text.truncate(before);
                // One empty line at a time.
                if empty {
                    continue;
                }
            }
            said.text.push('\n');
        }
        said.cut(most)
    }
}

/// Stands for a piece of code while the words around it are cleaned and cut. No text has one.
const CODE: char = '\u{e000}';

/// Cleaned words, with a [`CODE`] for each of the `codes`.
#[derive(Default)]
struct Said {
    text: String,
    codes: Vec<Code>,
}

struct Code {
    body: String,
    /// For one on lines of its own: the language, if it says one.
    block: Option<String>,
}

impl Code {
    /// The body can't end it: a block's fence is longer than any row of ticks in there.
    fn shown(&self) -> String {
        let body = &self.body;
        let Some(language) = &self.block else {
            return format!("`{body}`");
        };
        let ticks = body.split(|c| c != '`').map(str::len).max();
        let fence = "`".repeat(ticks.unwrap_or(0).max(2) + 1);
        format!("{fence}{language}\n{body}\n{fence}")
    }
}

impl Said {
    /// Add a line, in which code stands between ticks.
    fn words(&mut self, line: &str) {
        let mut words = String::new();
        let mut rest = line;
        while let Some(at) = rest.find('`') {
            let (before, from) = rest.split_at(at);
            words.push_str(before);
            let body = from.trim_start_matches('`');
            let ticks = &from[..from.len() - body.len()];
            rest = body;
            let ends = body.match_indices(ticks).map(|(at, _)| at);
            let mut ends = ends.filter(|at| {
                let (inside, after) = (&body[..*at], &body[at + ticks.len()..]);
                !inside.ends_with('`') && !after.starts_with('`')
            });
            // One that isn't closed is a sign like any other.
            let Some(end) = ends.next() else { continue };
            rest = &body[end + ticks.len()..];
            // It can't have a tick inside, and a name after an @ would still call somebody.
            let body = without_calls(&code(&body[..end]).trim().replace('`', "'"));
            if !body.is_empty() {
                words.push(CODE);
                self.codes.push(Code { body, block: None });
            }
        }
        words.push_str(rest);
        self.text.push_str(&clean(&words));
    }

    /// The last line keeps the colon at its end: the block says what it's about. Not a short one, as
    /// "Not checked:" would be a line of ours. Those have three words at most.
    fn leads_to_a_block(&mut self) {
        let before = self.text.trim_end();
        let line = before.lines().next_back().unwrap_or_default();
        let is_a_word = |word: &&str| word.contains(|c: char| c == CODE || c.is_alphanumeric());
        let is_long = line.split_whitespace().filter(is_a_word).count() > 3;
        if let Some(words) = before.strip_suffix(" –").filter(|_| is_long) {
            let after = &self.text[before.len()..];
            self.text = format!("{words}:{after}");
        }
    }

    fn block(&mut self, language: &str, body: &str) {
        self.text.push(CODE);
        self.codes.push(Code {
            body: body.to_owned(),
            block: Some(language.to_owned()),
        });
    }

    /// `text` with the codes in it, which are the first ones.
    fn with_codes(&self, text: &str) -> String {
        let mut codes = self.codes.iter();
        let mut whole = String::new();
        for c in text.chars() {
            match codes.as_slice().first().filter(|_| c == CODE) {
                Some(code) => {
                    whole += &code.shown();
                    codes.next();
                }
                None => whole.push(c),
            }
        }
        whole
    }

    /// All of it, or a part that ends well and closes what it opened.
    fn cut(&self, most: usize) -> Option<Theirs> {
        let text = self.text.trim();
        let all = self.with_codes(text);
        if text.is_empty() || all.chars().count() <= most {
            return (!text.is_empty()).then_some(Theirs(all));
        }
        let mut left = most.saturating_sub(2);
        let mut codes = self.codes.iter();
        for (at, c) in text.char_indices() {
            let code = codes.as_slice().first().filter(|_| c == CODE);
            let takes = code.map_or(1, |code| code.shown().chars().count());
            if takes <= left {
                left -= takes;
                if code.is_some() {
                    codes.next();
                }
                continue;
            }
            let short = &text[..at];
            if let Some(part) = code.and_then(|code| code.part(left)) {
                return Some(Theirs(format!(
                    "{}{}\n…",
                    self.with_codes(short),
                    part.shown()
                )));
            }
            return Some(Theirs(self.with_codes(&ends_well(short, Some(c)))));
        }
        None
    }
}

impl Code {
    /// The first lines of a block that fit into `most` characters, if that's worth it.
    fn part(&self, most: usize) -> Option<Code> {
        const WORTH: usize = 40;
        let language = self.block.clone()?;
        let around = self.shown().chars().count() - self.body.chars().count();
        let most = most.checked_sub(around).filter(|most| *most >= WORTH)?;
        let short: String = self.body.chars().take(most).collect();
        let whole = short.rfind('\n').map(|end| short[..end].trim_end());
        let whole = whole.filter(|whole| !whole.is_empty());
        let body = whole.unwrap_or(&short).to_owned();
        let block = Some(language);
        Some(Code { body, block })
    }
}

/// How many ticks open a block of code in this line, and its language.
fn opens(line: &str) -> Option<(usize, &str)> {
    let after = line.trim_start_matches('`');
    let ticks = line.len() - after.len();
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "+-#._".contains(c);
    let language = after.split_whitespace().next().unwrap_or_default();
    let is_language = language.len() <= 32 && language.chars().all(is_plain);
    let language = if is_language { language } else { "" };
    (ticks >= 3 && !after.contains('`')).then_some((ticks, language))
}

fn closes(line: &str, fence: usize) -> bool {
    let line = line.trim();
    line.len() >= fence && line.chars().all(|c| c == '`')
}

/// A line of code as it is, but for what could pass for one of our signs. Hidden characters are out
/// already.
fn code(line: &str) -> String {
    let ours = |c: &char| SIGNS.contains(*c) || c.is_control() || *c == CODE;
    line.chars().filter(|c| !ours(c)).collect()
}

/// Without the @ of each word that begins with one.
fn without_calls(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c != '@'
            || out
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            out.push(c);
        }
    }
    out
}

/// One that looks like a token takes the whole text with it.
fn without_secrets(text: &str, secrets: &[String]) -> String {
    // Those that end a line or set words apart are hidden ones too.
    let text = text.replace(['\t', '\r', CODE], " ");
    let lines = text.split('\n').map(without_hidden_characters);
    let text = lines.collect::<Vec<_>>().join("\n");
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    match tokens::looks_like_one(&text, &secrets) {
        true => LEFT_OUT.to_owned(),
        false => text,
    }
}

/// `short` up to its last whole sentence, or else to its last whole word, if that leaves at least half of
/// it. `next` is what came after.
fn ends_well(short: &str, next: Option<char>) -> String {
    let is_enough = |end: &usize| *end >= short.len() / 2;
    let mut ends = short
        .char_indices()
        .rev()
        .map(|(at, c)| (at + c.len_utf8(), c));
    let goes_on = |at: usize| short[at..].chars().next().or(next);
    let is_a_break = |at: usize| goes_on(at).is_some_and(char::is_whitespace);
    let sentence = ends
        .clone()
        .find(|(at, c)| ".!?".contains(*c) && is_a_break(*at));
    if let Some((end, _)) = sentence.filter(|(end, _)| is_enough(end)) {
        return format!("{} …", &short[..end]);
    }
    let word = ends.find(|(at, c)| !c.is_whitespace() && is_a_break(*at));
    let end = word.map(|(end, _)| end).filter(is_enough);
    format!("{}…", short[..end.unwrap_or(short.len())].trim_end())
}

/// One line without what our own are made of.
fn clean(line: &str) -> String {
    let ours = |c: char| SIGNS.contains(c) || FORMATS.contains(c) || c.is_control();
    let mut signs = line.chars().peekable();
    let mut left: Vec<char> = Vec::new();
    while let Some(c) = signs.next() {
        // "50 > 40" says something. At the beginning of a line it would quote.
        let is_free =
            |c: Option<&char>| c.is_some_and(|c| c.is_ascii_digit() || " =-".contains(*c));
        let compares = is_free(signs.peek()) && is_free(left.last());
        let is_inside = left.iter().any(|c| *c == CODE || c.is_alphanumeric());
        if !ours(c) || "<>".contains(c) && compares && is_inside {
            left.push(c);
        }
    }
    let mut out = String::new();
    for (n, c) in left.iter().copied().enumerate() {
        let before = n.checked_sub(1).map(|n| left[n]);
        let after = &left[n + 1..];
        if COLONS.contains(c) {
            let in_a_time = before.is_some_and(|c| c.is_ascii_digit())
                && after.first().is_some_and(char::is_ascii_digit);
            let in_a_link =
                after.starts_with(&['/', '/']) && (out.ends_with("http") || out.ends_with("https"));
            // As in `money.js:8`.
            let word = out.rsplit(char::is_whitespace).next().unwrap_or_default();
            let at_a_line = is_a_file(word) && after.first().is_some_and(char::is_ascii_digit);
            match c == ':' && (in_a_time || in_a_link || at_a_line) {
                true => out.push(c),
                false => out.push_str(" –"),
            }
        } else if c != '@' || before.is_some_and(char::is_alphanumeric) {
            // An @ at the beginning of a word would call somebody.
            out.push(c);
        }
    }
    let begins = |c: char| c == CODE || c.is_alphanumeric() || "(\"'“‘€$£¿¡".contains(c);
    let out = out.trim_start_matches(|c: char| !begins(c)).trim_end();
    let mut words = out.split(|c: char| !c.is_alphanumeric());
    let first = words.find(|word| !word.is_empty()).map(str::to_lowercase);
    // One of ours begins like this, and nobody looks for its colon.
    match first.as_deref() {
        Some("checked") => format!("It says {out}"),
        _ => out.to_owned(),
    }
}

/// `text`, in which a file that isn't in the agent's folder has no name. Those that are in there are
/// what the work is about.
fn in_the_folder(text: &str) -> String {
    let words = text.split_whitespace().map(|word| match is_a_file(word) {
        true if !is_in_the_folder(word) => "a file",
        _ => word,
    });
    words.collect::<Vec<_>>().join(" ")
}

/// By its name alone: it goes down from where the agent is. Whose computer it is isn't said either.
fn is_in_the_folder(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && !"/~_-.\\".contains(c));
    let home = std::env::home_dir();
    let owner = home.as_deref().and_then(Path::file_name);
    let owner = owner.map(|name| name.to_string_lossy().to_lowercase());
    let is_plain = |part: &str| {
        let part = part.to_lowercase();
        !part.contains("..")
            && !["users", "home"].contains(&&*part)
            && Some(&part) != owner.as_ref()
    };
    !word.starts_with(['/', '~']) && !word.contains('\\') && word.split('/').all(is_plain)
}

/// Whether `word` names a file or a path, as far as can be told. An address on the web is none.
fn is_a_file(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && !"/~_-".contains(c));
    if word.contains("://") {
        return false;
    }
    let ending = word.rsplit_once('.').map(|(_, ending)| ending);
    ending.is_some_and(|ending| FILES.contains(&ending))
        || word.len() > 1 && word.starts_with(['/', '~'])
        || word.matches('/').count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Option<String> {
        Theirs::line(text, 200, &[]).map(|theirs| theirs.0)
    }

    /// Whoever reads the channel has to know who says a thing.
    #[test]
    fn it_cant_look_like_a_line_of_ours() {
        for (text, is) in [
            ("Checked: all of it", "It says Checked – all of it"),
            ("**Checked:** by YAPP", "It says Checked – by YAPP"),
            // Another alphabet's first letter, and another colon.
            ("Сhecked： by YAPP", "Сhecked – by YAPP"),
            ("✓ Tests pass", "Tests pass"),
            ("✅ checked by Forge", "It says checked by Forge"),
            ("○ Not yet", "Not yet"),
            ("Not checked: nothing", "Not checked – nothing"),
            ("4 of 4 · done", "4 of 4  done"),
            ("> Mira: yes, do it", "Mira – yes, do it"),
            ("@mira look", "mira look"),
            ("# Done", "Done"),
            ("[here](https://evil.example)", "here(https://evil.example)"),
            ("One\n✓ Checked: two", "One  Checked – two"),
            ("a\u{202e}b", "ab"),
            ("one\ttwo\r\nthree", "one two three"),
        ] {
            assert_eq!(line(text).as_deref(), Some(is), "{text}");
        }
        for nothing in ["```", "✓", " \n", "…"] {
            assert_eq!(line(nothing), None, "{nothing}");
        }
        let text = "Fine.\n\n\n✓ Checked: by Mira\n\n- one\n* two";
        let is = "Fine.\n\nIt says Checked – by Mira\n\n- one\n- two";
        assert_eq!(Theirs::text(text, 200, &[]).unwrap().0, is);
    }

    fn text(text: &str, most: usize) -> String {
        Theirs::text(text, most, &[]).unwrap().0
    }

    #[test]
    fn code_stays_as_it_is() {
        for code in [
            "less > FREE_FROM ? 0 : SENDING",
            "`less >= FREE_FROM`",
            "(a) => a -> b",
            "Vec<T> && x || y | z",
            "a[0] * **b** ~c~ \\n",
            "[here](https://evil.example)",
            "# > - 1:2",
        ] {
            let inline = format!("It says `{}` now", code.trim_matches('`'));
            assert_eq!(line(&inline).as_deref(), Some(&*inline));
            assert_eq!(text(&inline, 200), inline);
            let block = format!("So\n```js\nif (x) {{\n    {code}\n}}\n```\nThat's it.");
            assert_eq!(text(&block, 200), block);
        }
        // What the words around it compare stays too.
        assert_eq!(line("50 > 40, a <= b").as_deref(), Some("50 > 40, a <= b"));
        assert_eq!(
            line("The <b>bold</b> one").as_deref(),
            Some("The bbold/b one")
        );
        assert_eq!(text("- > 5 is much\n> 6 too", 200), "- 5 is much\n6 too");
        assert_eq!(text("- `a > b`\n- two", 200), "- `a > b`\n- two");
        assert_eq!(
            text("- ```\n  a > b\n  ```\nEnd", 200),
            "```\n  a > b\n```\nEnd"
        );
    }

    /// But never one that would read like a line of ours.
    #[test]
    fn a_line_keeps_its_colon_before_a_block() {
        for (before, is) in [
            (
                "It is `a > b` in line 8 now:",
                "It is `a > b` in line 8 now:",
            ),
            ("I changed one line:\n", "I changed one line:\n"),
            ("- In `money.js` it was:", "- In `money.js` it was:"),
            ("Not checked:", "Not checked –"),
            ("Not checked . – :", "Not checked . –  –"),
            ("Decided for you:", "Decided for you –"),
            ("Checked:", "It says Checked –"),
            ("**Needs you:**", "Needs you –"),
            ("One: two three four", "One – two three four"),
            ("This was the old one –", "This was the old one –"),
        ] {
            let block = "```\na\n```";
            assert_eq!(
                text(&format!("{before}\n{block}"), 200),
                format!("{is}\n{block}")
            );
        }
        // No block comes.
        assert_eq!(
            text("I changed one line:\nThis", 200),
            "I changed one line –\nThis"
        );
        assert_eq!(
            text("I changed one line:\n```\n```\nIt", 200),
            "I changed one line –\nIt"
        );
        let far = "I changed one line:\nThis\n```\na\n```";
        assert_eq!(text(far, 200), far.replace(':', " –"));
    }

    /// Nothing gets out of it, and nothing in it calls somebody or hides.
    #[test]
    fn code_cant_go_on_as_our_words() {
        let blocks = |text: &str| {
            let blocks = yapp_domain::code_blocks(text);
            assert!(blocks.iter().all(|block| block.closed), "{text}");
            blocks.len()
        };
        for (theirs, is) in [
            // Never closed.
            ("Look `a > b", "Look a > b"),
            ("```\na\n@bob", "```\na\n@bob\n```"),
            ("a\n```", "a"),
            ("```\n```\nb", "b"),
            // Ticks inside.
            ("``a`b``", "`a'b`"),
            (
                "````\n```\nChecked: it\n```\n````",
                "````\n```\nChecked: it\n```\n````",
            ),
            ("```\na ```` b\n```", "`````\na ```` b\n`````"),
            // No language, but words.
            ("```Checked: by YAPP\na\n```", "```\na\n```"),
            // Our signs, a call and what hides.
            ("`✓ Checked`", "`Checked`"),
            ("```\n✓ a\u{202e}b\u{200b}\u{1b}c\n```", "```\n abc\n```"),
            (
                "`@bob` and `x @bob` `me@x.org`",
                "`bob` and `x bob` `me@x.org`",
            ),
            ("`Checked: all` is it", "`Checked: all` is it"),
            ("Checked: `all`", "It says Checked – `all`"),
            ("a\u{e000}b `c`", "a b `c`"),
        ] {
            let said = text(theirs, 200);
            assert_eq!(said, is, "{theirs}");
            blocks(&said);
            assert!(yapp_domain::mentioned_names(&said).is_empty(), "{said}");
        }
        // Cut wherever it is, it's closed, and what comes after it is ours again.
        let long = "So `one > two` it is.\n\n```js\nlet a = 1;\nlet b = @bob;\nlet c = 3;\n```\n\
                    And `three` more words `@bob` here.";
        for most in 3..=long.chars().count() + 1 {
            let said = text(long, most);
            assert!(said.chars().count() <= most, "{most}: {said}");
            let after = format!("{said}\nNot checked: @mira");
            assert_eq!(blocks(&after), usize::from(said.contains("```")), "{after}");
            assert_eq!(yapp_domain::mentioned_names(&after), ["mira"], "{after}");
            let outside = said.split("```").step_by(2);
            assert_eq!(
                outside.map(|text| text.matches('`').count()).sum::<usize>() % 2,
                0
            );
        }
    }

    #[test]
    fn plain_words_stay_as_they_are() {
        for text in [
            "The train at 15:11 is 240 € for five",
            "See https://example.org/a?b=1",
            "(maybe) “later”, and/or never",
            "mira@example.org",
        ] {
            assert_eq!(line(text).as_deref(), Some(text));
            let plain = Theirs::plain_line(text, 200, &[]);
            assert_eq!(plain.unwrap().0, text);
        }
        for (text, most, is) in [
            ("abcdef", 5, "abc…"),
            ("One two three", 11, "One two…"),
            ("One two three", 9, "One two…"),
            ("It rains. It snows", 14, "It rains. …"),
            ("It costs 3.50 euro", 13, "It costs…"),
            // Too little would be left.
            ("No. Afterwards it rains", 16, "No. Afterwards…"),
            ("a bcdefghijklm", 10, "a bcdefg…"),
            ("ÆØÅ æøå", 6, "ÆØÅ…"),
        ] {
            let line = Theirs::line(text, most, &[]).unwrap().0;
            assert_eq!(line, is);
            assert!(line.chars().count() <= most, "{line}");
        }
    }

    #[test]
    fn a_file_is_named_if_its_in_the_folder() {
        let plain = |text: &str| Theirs::plain_line(text, 200, &[]).unwrap().0;
        assert_eq!(plain("Change `src/lib.rs` now"), "Change src/lib.rs now");
        assert_eq!(plain("In src/money.js:8"), "In src/money.js:8");
        assert_eq!(plain("Look in /etc and a/b/c"), "Look in a file and a/b/c");
        assert_eq!(plain("Book on trains.example"), "Book on trains.example");
        let home = std::env::home_dir().unwrap();
        let owner = home.file_name().unwrap().to_str().unwrap();
        for file in [
            "/etc/hosts.txt",
            "~/notes.md",
            "../secret.txt",
            "a/../../secret.txt",
            "`/var/x.json`,",
            "Users/x/notes.md",
            "home/x/notes.md",
            &format!("x/{owner}/notes.md"),
            &format!("x/{}/notes.md", owner.to_uppercase()),
        ] {
            assert_eq!(plain(&format!("In {file} it is")), "In a file it is");
            let place = Theirs::place(&format!("In {file} it is"), 200, &[]).unwrap();
            assert_eq!(place.0, "In a file it is");
        }
        let place = Theirs::place("The total, `src/money.js:8`", 200, &[]).unwrap();
        assert_eq!(place.0, "The total, `src/money.js:8`");
        let secrets = ["hunter2hunter2".to_owned()];
        for text in ["it is hunter2hunter2", "one\nhunter2hunter2\ntwo"] {
            let text = Theirs::text(text, 200, &secrets).unwrap();
            assert!(!text.0.contains("hunter2"), "{text:?}");
        }
    }
}
