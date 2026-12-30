//! What's typed into a search, as words, and where a text has them. Each word is found as a word or
//! the start of one, whatever its case. The server keeps the words of docs by the same rule, so what
//! it finds in them is what's marked. (Messages are split by the database, nearly the same.)

use std::ops::Range;

/// Fewest letters of a word that's looked for: one letter begins nearly everything.
pub const MIN_SEARCH_WORD_CHARS: usize = 2;

/// The words of `typed` in small letters, in order. Everything but letters and digits is between
/// words, and those shorter than [`MIN_SEARCH_WORD_CHARS`] are left out.
pub fn search_words(typed: &str) -> Vec<String> {
    typed
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| word.chars().count() >= MIN_SEARCH_WORD_CHARS)
        .map(str::to_lowercase)
        .collect()
}

/// Words to look for in texts. None of them begins another: whatever has the longer one has both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchWords(Vec<String>);

/// Where a text has one of the [`SearchWords`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundWord {
    /// Which of them.
    pub nth: usize,
    /// The letters that were looked for, in bytes: not the rest of a longer word.
    pub at: Range<usize>,
}

impl SearchWords {
    /// Those of [`search_words`].
    pub fn typed(typed: &str) -> SearchWords {
        let all = search_words(typed);
        let mut words: Vec<String> = Vec::with_capacity(all.len());
        for (ix, word) in all.iter().enumerate() {
            let begins = |(at, other): (usize, &String)| {
                at != ix && other.starts_with(word.as_str()) && (other != word || at < ix)
            };
            if !all.iter().enumerate().any(begins) {
                words.push(word.clone());
            }
        }
        SearchWords(words)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Everywhere `text` has one of them, in order.
    pub fn places(&self, text: &str) -> Vec<FoundWord> {
        let mut places = Vec::new();
        let mut before = None;
        for (at, letter) in text.char_indices() {
            let starts = letter.is_alphanumeric() && !before.is_some_and(char::is_alphanumeric);
            before = Some(letter);
            if !starts {
                continue;
            }
            let word = &text[at..];
            let found = self.0.iter().enumerate();
            let mut found = found.filter_map(|(nth, looked)| Some((nth, begins(word, looked)?)));
            if let Some((nth, long)) = found.next() {
                places.push(FoundWord {
                    nth,
                    at: at..at + long,
                });
            }
        }
        places
    }

    /// Whether `places`, all of a text, have each of them. Not if there are none.
    pub fn are_all_in(&self, places: &[FoundWord]) -> bool {
        let is_there = |nth| places.iter().any(|place| place.nth == nth);
        !self.is_empty() && (0..self.0.len()).all(is_there)
    }
}

/// How many bytes of `text` are `small`, a word in small letters, if it begins with that.
fn begins(text: &str, small: &str) -> Option<usize> {
    let mut left = small.chars();
    let mut long = 0;
    for letter in text.chars() {
        if left.as_str().is_empty() {
            break;
        }
        // A letter may be two in small ones. It's all of it, or the word ends within it.
        for one in letter.to_lowercase() {
            if left.next().is_some_and(|wanted| wanted != one) {
                return None;
            }
        }
        long += letter.len_utf8();
    }
    left.as_str().is_empty().then_some(long)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, typed: &str) -> Vec<&'a str> {
        let places = SearchWords::typed(typed).places(text).into_iter();
        places.map(|place| &text[place.at]).collect()
    }

    fn has_all(text: &str, typed: &str) -> bool {
        let words = SearchWords::typed(typed);
        words.are_all_in(&words.places(text))
    }

    #[test]
    fn words_are_letters_and_digits_in_small() {
        assert_eq!(
            search_words("Board  GAME-night!"),
            ["board", "game", "night"]
        );
        assert_eq!(search_words("a b 'c' 42"), ["42"], "one letter is left out");
        assert_eq!(search_words("Blåbær på ØYA"), ["blåbær", "på", "øya"]);
        assert!(search_words(" &|! ").is_empty());
    }

    #[test]
    fn a_word_is_found_where_one_begins() {
        assert_eq!(
            found("Saves: old saves, autosave", "save"),
            ["Save", "save"]
        );
        assert_eq!(found("Ærlig ærfugl i Værøy", "ær"), ["Ær", "ær"]);
        assert_eq!(found("**Zul**-12 (zul_b)", "zul 12"), ["Zul", "12", "zul"]);
        assert_eq!(found("sav", "save"), [""; 0], "it ends too early");
        assert_eq!(found("anything", ""), [""; 0]);
        // İ is two letters in small, and stays whole.
        assert_eq!(found("Til İstanbul", "İstan"), ["İstan"]);
    }

    #[test]
    fn a_word_that_begins_another_is_the_same_search() {
        assert_eq!(
            SearchWords::typed("sav save sav"),
            SearchWords::typed("save")
        );
        assert_eq!(SearchWords::typed("save save"), SearchWords::typed("save"));
        assert!(has_all("Saves", "sav save"));
    }

    #[test]
    fn all_of_them_have_to_be_there() {
        assert!(has_all("Where old games save", "SAVE old"));
        assert!(!has_all("Where old games load", "save old"));
        assert!(!has_all("Where", ""), "nothing was typed");
    }
}
