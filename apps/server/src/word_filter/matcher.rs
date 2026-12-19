//! The word filter's matching (beta slice 5b): pure, no I/O.
//!
//! Both sides are normalized the same way ([`normalize`]): Unicode NFKC, lowercase, our
//! own leetspeak table, accents stripped, then look-alike letters mapped to one with
//! Unicode TR39's skeleton ([`skeleton`]). Then a pattern matches whole words, a
//! pattern ending in `*` matches as a prefix, and letters spaced or dotted apart
//! (`b a d`, `b.a.d`) are joined up for patterns of [`COLLAPSE_FROM`] letters or more.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Patterns this long or longer also match letters spaced apart: shorter ones would
/// match ordinary initials ("a b c").
const COLLAPSE_FROM: usize = 4;

/// One entry, ready to match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    /// Its words, normalized.
    words: Vec<String>,
    /// Ends in `*`: its last word matches as a prefix.
    prefix: bool,
}

impl Pattern {
    /// `None` if nothing is left to match once normalized (only spaces, digits or
    /// punctuation).
    pub fn new(typed: &str) -> Option<Pattern> {
        let typed = typed.trim();
        let (typed, prefix) = match typed.strip_suffix('*') {
            Some(rest) => (rest, true),
            None => (typed, false),
        };
        let words = words(&normalize(typed));
        (!words.is_empty()).then_some(Pattern { words, prefix })
    }

    /// What two patterns that match the same things share: a duplicate has the same.
    pub fn key(&self) -> String {
        let mut key = self.words.join(" ");
        if self.prefix {
            key.push('*');
        }
        key
    }

    fn letters(&self) -> usize {
        self.words.iter().map(|w| w.chars().count()).sum()
    }

    fn word_matches(&self, i: usize, word: &str) -> bool {
        let want = &self.words[i];
        match self.prefix && i + 1 == self.words.len() {
            true => word.starts_with(want.as_str()),
            false => word == want,
        }
    }

    fn matches_words(&self, text: &[String]) -> bool {
        let n = self.words.len();
        text.windows(n).any(|w| {
            w.iter()
                .enumerate()
                .all(|(i, word)| self.word_matches(i, word))
        })
    }

    /// Whether `text` (already through [`Text::new`]) holds it.
    pub fn matches(&self, text: &Text) -> bool {
        if self.matches_words(&text.words) {
            return true;
        }
        if self.letters() < COLLAPSE_FROM {
            return false;
        }
        // Spaced out: the whole pattern as one word, against runs of single letters.
        let joined = Pattern {
            words: vec![self.words.concat()],
            prefix: self.prefix,
        };
        joined.matches_words(&text.collapsed)
    }
}

/// A message's text, normalized once for every pattern.
pub struct Text {
    words: Vec<String>,
    /// Runs of single letters ("b a d") joined into one word.
    collapsed: Vec<String>,
}

impl Text {
    pub fn new(text: &str) -> Text {
        let words = words(&normalize(text));
        let collapsed = collapse(&words);
        Text { words, collapsed }
    }
}

/// The first of `patterns` that `text` holds.
pub fn first_match<'a>(
    patterns: impl IntoIterator<Item = &'a Pattern>,
    text: &str,
) -> Option<&'a Pattern> {
    let text = Text::new(text);
    patterns.into_iter().find(|p| p.matches(&text))
}

/// NFKC, lowercase, leetspeak, no accents, look-alikes mapped: both sides of a match
/// go through this.
pub fn normalize(text: &str) -> String {
    let folded: String = text.nfkc().flat_map(char::to_lowercase).map(leet).collect();
    let plain = strip_marks(&folded);
    strip_marks(&skeleton(&plain).to_lowercase())
}

/// Look-alike letters mapped to one of them (Cyrillic "а" to Latin "a", and so on):
/// Unicode TR39's skeleton, which also drops every Default_Ignorable_Code_Point (zero-
/// width spaces and joiners, soft hyphens, variation selectors, bidi controls, tag
/// characters), so none of them splits a word. The one place that names the crate.
pub fn skeleton(text: &str) -> String {
    unicode_security::confusable_detection::skeleton(text).collect()
}

/// Accents and other combining marks dropped (decomposing first).
fn strip_marks(text: &str) -> String {
    text.nfd().filter(|c| !is_combining_mark(*c)).collect()
}

/// Digits and signs used as letters, which TR39 doesn't count as look-alikes.
fn leet(c: char) -> char {
    match c {
        '0' => 'o',
        '1' => 'i',
        '3' => 'e',
        '4' => 'a',
        '5' | '$' => 's',
        '@' => 'a',
        other => other,
    }
}

/// The runs of letters in `text`.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `words` with each run of two or more one-letter words joined into one.
fn collapse(words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut run = String::new();
    let mut run_len = 0;
    for w in words {
        if w.chars().count() == 1 {
            run.push_str(w);
            run_len += 1;
            continue;
        }
        if run_len >= 2 {
            out.push(std::mem::take(&mut run));
        }
        run.clear();
        run_len = 0;
    }
    if run_len >= 2 {
        out.push(run);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(pattern: &str, text: &str) -> bool {
        Pattern::new(pattern).unwrap().matches(&Text::new(text))
    }

    #[test]
    fn the_filter_sees_through_case_accents_and_lookalikes() {
        let cases = [
            // (pattern, text, matches)
            ("darn", "well darn it", true),
            ("darn", "Well DARN it", true),
            ("darn", "dárn", true),
            ("darn", "d\u{0430}rn", true), // Cyrillic a
            ("darn", "ｄａｒｎ", true),    // fullwidth
            ("darn", "d4rn", true),
            ("darn", "d@rn", true),
            ("spam", "$p4m", true),
            ("toil", "t01l", true),
            ("darn", "d a r n", true),
            ("darn", "d.a.r.n!", true),
            ("darn", "d-a-r-n", true),
            ("bad", "b a d", false), // too short to collapse
            ("darn*", "darnedest", true),
            ("darn*", "undarned", false),
            ("bad word", "what a bad  word", true),
            ("bad word", "bad, word", true),
            ("bad word", "bad sword", false),
            // Not inside a longer, innocent word (the Scunthorpe problem).
            ("ass", "a classic assessment", false),
            ("ass", "pass the salt", false),
            ("cock", "a peacock and a cockpit", false),
            ("hell", "hello, shell", false),
            ("darn", "darned", false),
            ("darn", "", false),
            // Invisible characters inside a word don't split it: TR39's skeleton drops
            // every Default_Ignorable_Code_Point.
            ("darn", "da\u{200B}rn", true),         // zero-width space
            ("darn", "da\u{00AD}rn", true),         // soft hyphen
            ("darn", "da\u{202E}rn", true),         // right-to-left override
            ("darn", "d\u{2060}arn\u{FE0F}", true), // word joiner, variation selector
            ("darn", "dar\u{E0041}n", true),        // a tag character
            ("da\u{200D}rn", "darn", true),         // in the pattern too
        ];
        for (pattern, text, want) in cases {
            assert_eq!(hit(pattern, text), want, "{pattern:?} in {text:?}");
        }
    }

    #[test]
    fn duplicates_are_found_after_normalizing() {
        let key = |p: &str| Pattern::new(p).unwrap().key();
        assert_eq!(key("Darn"), key("d4rn"));
        assert_eq!(key("dárn"), key("d\u{0430}rn"));
        assert_ne!(key("darn"), key("darn*"));
        assert!(Pattern::new("  ").is_none());
        assert!(Pattern::new("!!").is_none());
        assert!(Pattern::new("*").is_none());
    }

    #[test]
    fn the_first_match_is_returned() {
        let ps = [Pattern::new("foo").unwrap(), Pattern::new("bar").unwrap()];
        assert_eq!(
            first_match(&ps, "a bar here").map(Pattern::key),
            Some("bar".into())
        );
        assert!(first_match(&ps, "nothing").is_none());
    }
}
