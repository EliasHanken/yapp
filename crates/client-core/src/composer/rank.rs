//! How well a query matches an action: the start of a term beats the start of a word
//! in it, which beats anywhere in it. Case is ignored.

/// How a query matched, best first (the derived order is the ranking).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchKind {
    /// The term starts with it (`po` in `poll`). An empty query matches everything so.
    Prefix,
    /// A word inside the term starts with it (`sm` in `Alice Smith`, `up` in `thumbs_up`).
    WordStart,
    /// It's somewhere inside the term (`ll` in `poll`).
    Substring,
    /// Only the other words people use for it begin so (`screenshot` for "Send part of
    /// your screen").
    Also,
}

/// How `query` matches `term`, if at all.
pub fn match_kind(query: &str, term: &str) -> Option<MatchKind> {
    let query = query.to_lowercase();
    let term = term.to_lowercase();
    if term.starts_with(&query) {
        return Some(MatchKind::Prefix);
    }
    // A word starts after anything that isn't a letter or digit (a space, `_`, `-`).
    let mut word_starts = term
        .char_indices()
        .filter(|(_, c)| !c.is_alphanumeric())
        .map(|(at, c)| at + c.len_utf8());
    if word_starts.any(|at| term.get(at..).is_some_and(|w| w.starts_with(&query))) {
        return Some(MatchKind::WordStart);
    }
    term.contains(&query).then_some(MatchKind::Substring)
}

/// The best way `query` matches any of `terms`.
pub fn best_match<S: AsRef<str>>(query: &str, terms: &[S]) -> Option<MatchKind> {
    terms
        .iter()
        .filter_map(|t| match_kind(query, t.as_ref()))
        .min()
}

/// [`best_match`], and after it the other words people use for an action (`also`): every
/// word typed begins one of them, or of its names.
pub fn action_match<S: AsRef<str>>(query: &str, terms: &[S], also: &str) -> Option<MatchKind> {
    best_match(query, terms).or_else(|| {
        let query = query.to_lowercase();
        let known: Vec<String> = (terms.iter().map(AsRef::as_ref).chain([also]))
            .flat_map(|t| t.split(|c: char| !c.is_alphanumeric()))
            .map(str::to_lowercase)
            .collect();
        let begins = |typed: &str| known.iter().any(|word| word.starts_with(typed));
        let mut typed = query.split_whitespace();
        (!also.is_empty() && typed.all(begins)).then_some(MatchKind::Also)
    })
}

/// How much of `term`'s start `query` typed, in bytes of `term` (case ignored), to show
/// it lit: 2 for `ro` in `Roll`, 0 when `term` doesn't start with it.
pub fn typed_prefix(query: &str, term: &str) -> usize {
    let mut typed = query.chars().flat_map(char::to_lowercase);
    let mut end = 0;
    let mut chars = term.char_indices();
    loop {
        let Some(want) = typed.next() else {
            return end;
        };
        let Some((at, got)) = chars.next() else {
            return 0;
        };
        let mut lower = got.to_lowercase();
        // A letter that lowercases to several is matched whole or not at all.
        if lower.next() != Some(want) || lower.next().is_some() {
            return 0;
        }
        end = at + got.len_utf8();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_beats_a_word_start_beats_a_substring() {
        assert_eq!(match_kind("po", "poll"), Some(MatchKind::Prefix));
        assert_eq!(
            match_kind("PO", "Poll"),
            Some(MatchKind::Prefix),
            "case ignored"
        );
        assert_eq!(match_kind("sm", "Alice Smith"), Some(MatchKind::WordStart));
        assert_eq!(match_kind("up", "thumbs_up"), Some(MatchKind::WordStart));
        assert_eq!(match_kind("ll", "poll"), Some(MatchKind::Substring));
        assert_eq!(match_kind("x", "poll"), None);
        assert!(MatchKind::Prefix < MatchKind::WordStart);
        assert!(MatchKind::WordStart < MatchKind::Substring);
    }

    #[test]
    fn other_words_come_after_any_name_and_only_from_their_start() {
        let how = |query| action_match(query, &["Sign out"], "log logout switch account");
        assert_eq!(how("sig"), Some(MatchKind::Prefix));
        assert_eq!(how("log out"), Some(MatchKind::Also), "one of each");
        assert_eq!(how("LOGO"), Some(MatchKind::Also));
        assert_eq!(how("witch"), None, "not inside a word");
        assert_eq!(action_match("x", &["poll"], ""), None);
        assert!(MatchKind::Substring < MatchKind::Also);
    }

    #[test]
    fn an_empty_query_matches_everything_as_a_prefix() {
        assert_eq!(match_kind("", "anything"), Some(MatchKind::Prefix));
    }

    #[test]
    fn the_typed_start_of_a_name_is_measured_to_light_it() {
        assert_eq!(typed_prefix("r", "roll"), 1);
        assert_eq!(typed_prefix("RO", "roll"), 2);
        assert_eq!(typed_prefix("", "roll"), 0);
        assert_eq!(typed_prefix("ll", "roll"), 0, "not its start");
        assert_eq!(typed_prefix("rolls", "roll"), 0, "longer than it");
        assert_eq!(typed_prefix("é", "école"), "é".len());
    }

    #[test]
    fn the_best_term_counts() {
        let terms = ["bob", "Bob Alder"];
        assert_eq!(best_match("al", &terms), Some(MatchKind::WordStart));
        assert_eq!(best_match("bo", &terms), Some(MatchKind::Prefix));
        assert_eq!(best_match("z", &terms), None);
        assert_eq!(best_match::<&str>("a", &[]), None);
    }
}
