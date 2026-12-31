//! What was understood since the beginning. macOS says all of it again with each word, but after a
//! pause it may begin anew with what came since: what it said before must not be lost then.

#[derive(Debug, Default)]
pub(super) struct SoFar {
    /// What it is done with.
    before: String,
    /// What it still changes.
    now: String,
}

impl SoFar {
    /// macOS says `text` now. `done`: it won't come back to it.
    pub(super) fn says(&mut self, text: &str, done: bool) {
        let text = text.trim();
        // It went on with all of it after all.
        if text.starts_with(&self.before) {
            self.before.clear();
        }
        self.goes_on(text, done);
    }

    /// `text` is what came since the last that was `done`, and never more.
    pub(super) fn goes_on(&mut self, text: &str, done: bool) {
        let text = text.trim();
        // The last word may come without any text.
        if !text.is_empty() {
            text.clone_into(&mut self.now);
        }
        if done {
            self.before = self.all();
            self.now.clear();
        }
    }

    pub(super) fn all(&self) -> String {
        match (self.before.is_empty(), self.now.is_empty()) {
            (_, true) => self.before.clone(),
            (true, _) => self.now.clone(),
            (false, false) => format!("{} {}", self.before, self.now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(said: &[(&str, bool)]) -> String {
        let mut so_far = SoFar::default();
        for (text, done) in said {
            so_far.says(text, *done);
        }
        so_far.all()
    }

    #[test]
    fn each_word_takes_the_place_of_what_was_guessed_before_it() {
        let said = [("at", false), ("add the", false), ("add the boat", true)];
        assert_eq!(after(&said), "add the boat");
        assert_eq!(after(&[]), "");
    }

    #[test]
    fn what_comes_after_a_pause_is_added_whether_macos_begins_anew_or_not() {
        let anew = [("add the boat", true), ("and", false), ("and a sea", true)];
        assert_eq!(after(&anew), "add the boat and a sea");
        let on = [("add the boat", true), ("add the boat and a sea", true)];
        assert_eq!(after(&on), "add the boat and a sea");
    }

    #[test]
    fn stretches_are_added_even_if_one_begins_as_the_last_did() {
        let mut so_far = SoFar::default();
        for (text, done) in [
            ("no", false),
            ("no", true),
            ("no way", false),
            ("no way", true),
        ] {
            so_far.goes_on(text, done);
        }
        assert_eq!(so_far.all(), "no no way");
    }

    #[test]
    fn an_empty_last_word_takes_nothing_away() {
        assert_eq!(
            after(&[("add the boat", false), ("", true)]),
            "add the boat"
        );
        assert_eq!(after(&[("add the boat", true), ("", true)]), "add the boat");
    }
}
