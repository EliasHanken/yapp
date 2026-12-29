//! Finding a page by its name: which names have what's typed in them, and where in them it is.

use std::ops::Range;

/// The words of what's typed, small letters only.
pub(super) fn words(typed: &str) -> Vec<String> {
    typed.split_whitespace().map(str::to_lowercase).collect()
}

/// `name` in small letters, with where each byte of it comes from in `name`: some letters are
/// longer or shorter in small.
fn small(name: &str) -> (String, Vec<usize>) {
    let mut lower = String::with_capacity(name.len());
    let mut from = Vec::with_capacity(name.len() + 1);
    for (at, letter) in name.char_indices() {
        for small in letter.to_lowercase() {
            lower.push(small);
            from.resize(lower.len(), at);
        }
    }
    from.push(name.len());
    (lower, from)
}

/// Where each of `words` first is in `name`, in order and without overlaps.
pub(super) fn marks(name: &str, words: &[String]) -> Vec<Range<usize>> {
    let (lower, from) = small(name);
    let mut found: Vec<Range<usize>> = (words.iter())
        .filter_map(|word| {
            let at = lower.find(word.as_str())?;
            let start = from[at];
            // To the end of the letter the match ends in.
            let last = from[at + word.len() - 1];
            let letter = name[last..].chars().next().map_or(0, char::len_utf8);
            Some(start..last + letter)
        })
        .collect();
    found.sort_by_key(|mark| mark.start);
    let mut apart: Vec<Range<usize>> = Vec::new();
    for mark in found {
        match apart.last_mut() {
            Some(before) if mark.start <= before.end => before.end = before.end.max(mark.end),
            _ => apart.push(mark),
        }
    }
    apart
}

/// How well `name` fits, the best first; `None` if one of `words` isn't in it.
pub(super) fn rank(name: &str, words: &[String]) -> Option<usize> {
    let lower = name.to_lowercase();
    let places = words.iter().map(|word| lower.find(word.as_str()));
    let first = places.collect::<Option<Vec<_>>>()?.into_iter().min()?;
    let starts_a_word = lower[..first]
        .chars()
        .next_back()
        .is_none_or(|before| !before.is_alphanumeric());
    Some(match (first, starts_a_word) {
        (0, _) => 0,
        (_, true) => 1,
        (_, false) => 2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(name: &str, typed: &str) -> Vec<String> {
        let marks = marks(name, &words(typed)).into_iter();
        marks.map(|mark| name[mark].to_owned()).collect()
    }

    #[test]
    fn every_word_has_to_be_in_the_name() {
        let is_in = |name: &str, typed: &str| rank(name, &words(typed)).is_some();
        assert!(is_in("Moving old saves", "SAVE mov"));
        assert!(!is_in("Moving old saves", "save new"));
        assert!(!is_in("Moving old saves", "  "), "nothing was typed");
    }

    #[test]
    fn names_that_start_with_it_come_first() {
        let rank = |name: &str| rank(name, &words("save"));
        assert_eq!(rank("Save format"), Some(0));
        assert_eq!(rank("Where saves are kept"), Some(1));
        assert_eq!(rank("Autosave"), Some(2));
    }

    #[test]
    fn whats_typed_is_marked_where_it_is() {
        assert_eq!(marked("Moving old Saves", "save mo"), ["Mo", "Save"]);
        assert_eq!(marked("Saves", "sav ave"), ["Save"], "as one");
        assert_eq!(marked("Rules", "x"), [""; 0]);
        // İ is longer in small letters, and stays whole.
        assert_eq!(marked("Bİr Æble", "bi æb"), ["Bİ", "Æb"]);
        assert_eq!(marked("İİİ save", "save"), ["save"]);
    }
}
