//! Words of the AI's, made fit to stand beside ours. Whoever plants words in a file can have the AI
//! write anything, so what makes a line look like the program's is taken out: labels with a colon,
//! ticks, and what formats.

use serde::{Deserialize, Serialize};
use yapp_domain::without_hidden_characters;

use crate::tokens;

const LEFT_OUT: &str = "(left out, as it looked like a password or key)";
/// What our own lines begin with or are made of.
const SIGNS: &str = "✓✔☑✅🗸√○◯●•·…⋯";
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

    /// As one line of at most `most` characters, or nothing if nothing is left.
    pub fn line(text: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
        let text = without_secrets(text, secrets);
        let text = clean(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        cut(&text, most)
    }

    /// The same without the names of files.
    pub fn plain_line(text: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
        let text = without_secrets(text, secrets);
        let words = text.split_whitespace().map(|word| match is_a_file(word) {
            true => "a file",
            false => word,
        });
        cut(&clean(&words.collect::<Vec<_>>().join(" ")), most)
    }

    /// With its lines, and `- ` for a list.
    pub fn text(text: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
        let mut whole: Vec<String> = Vec::new();
        for line in without_secrets(text, secrets).lines().map(str::trim) {
            let point = ["- ", "* ", "• "]
                .iter()
                .any(|point| line.starts_with(point));
            let line = match (clean(line), point) {
                (line, true) if !line.is_empty() => format!("- {line}"),
                (line, _) => line,
            };
            // One empty line at a time.
            if !line.is_empty() || whole.last().is_some_and(|last| !last.is_empty()) {
                whole.push(line);
            }
        }
        cut(&whole.join("\n"), most)
    }
}

/// One that looks like a token takes the whole text with it.
fn without_secrets(text: &str, secrets: &[String]) -> String {
    // Those that end a line or set words apart are hidden ones too.
    let text = text.replace(['\t', '\r'], " ");
    let lines = text.split('\n').map(without_hidden_characters);
    let text = lines.collect::<Vec<_>>().join("\n");
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    match tokens::looks_like_one(&text, &secrets) {
        true => LEFT_OUT.to_owned(),
        false => text,
    }
}

fn cut(text: &str, most: usize) -> Option<Theirs> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= most {
        return Some(Theirs(text.to_owned()));
    }
    let short: String = text.chars().take(most.saturating_sub(2)).collect();
    let next = text.chars().nth(short.chars().count());
    Some(Theirs(ends_well(&short, next)))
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
    let ours = |c: &char| SIGNS.contains(*c) || FORMATS.contains(*c) || c.is_control();
    let left: Vec<char> = line.chars().filter(|c| !ours(c)).collect();
    let mut out = String::new();
    for (n, c) in left.iter().copied().enumerate() {
        let before = n.checked_sub(1).map(|n| left[n]);
        let after = &left[n + 1..];
        if COLONS.contains(c) {
            let in_a_time = before.is_some_and(|c| c.is_ascii_digit())
                && after.first().is_some_and(char::is_ascii_digit);
            let in_a_link =
                after.starts_with(&['/', '/']) && (out.ends_with("http") || out.ends_with("https"));
            match c == ':' && (in_a_time || in_a_link) {
                true => out.push(c),
                false => out.push_str(" –"),
            }
        } else if c != '@' || before.is_some_and(char::is_alphanumeric) {
            // An @ at the beginning of a word would call somebody.
            out.push(c);
        }
    }
    let begins = |c: char| c.is_alphanumeric() || "(\"'“‘€$£¿¡".contains(c);
    let out = out.trim_start_matches(|c: char| !begins(c)).trim_end();
    let mut words = out.split(|c: char| !c.is_alphanumeric());
    let first = words.find(|word| !word.is_empty()).map(str::to_lowercase);
    // One of ours begins like this, and nobody looks for its colon.
    match first.as_deref() {
        Some("checked") => format!("It says {out}"),
        _ => out.to_owned(),
    }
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
        let text = "Fine.\n\n\n✓ Checked: by Mira\n```\n- one\n* two";
        let is = "Fine.\n\nIt says Checked – by Mira\n\n- one\n- two";
        assert_eq!(Theirs::text(text, 200, &[]).unwrap().0, is);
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
    fn a_step_names_no_file_and_nothing_a_token() {
        let plain = |text: &str| Theirs::plain_line(text, 200, &[]).unwrap().0;
        assert_eq!(plain("Change `src/lib.rs` now"), "Change a file now");
        assert_eq!(plain("Look in /etc and a/b/c"), "Look in a file and a file");
        assert_eq!(plain("Book on trains.example"), "Book on trains.example");
        let secrets = ["hunter2hunter2".to_owned()];
        for text in ["it is hunter2hunter2", "one\nhunter2hunter2\ntwo"] {
            let text = Theirs::text(text, 200, &secrets).unwrap();
            assert!(!text.0.contains("hunter2"), "{text:?}");
        }
    }
}
