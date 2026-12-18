//! The suggestion session: what's being typed at the caret that opens a list (`/name`
//! at the start of a draft, `@name`, `:code`), where it is, and its query.

use std::ops::Range;

use super::source::{Query, Trigger};
use crate::commands::command_being_typed;
use crate::emoji::shortcode_at;

/// What's being typed that a list completes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub trigger: Trigger,
    /// Its bytes in the draft (the trigger character included): a pick replaces them.
    pub range: Range<usize>,
    /// What's typed after the trigger, up to the caret.
    pub query: String,
}

impl Session {
    /// The session at `cursor` in `text`, if one is being typed there: a command name
    /// (the whole draft, before any space), else a mention, else an emoji shortcode.
    /// Nothing in a code block: what's typed there stays as typed.
    pub fn at(text: &str, cursor: usize) -> Option<Session> {
        if cursor > text.len() || crate::format::in_code_block(text, cursor) {
            return None;
        }
        let (trigger, range, query) = if let Some(name) = command_being_typed(text) {
            (Trigger::Command, 0..text.len(), name)
        } else if let Some((range, name)) = yapp_domain::mention_at(text, cursor) {
            (Trigger::Mention, range, name)
        } else {
            let (range, code) = shortcode_at(text, cursor)?;
            (Trigger::Emoji, range, code)
        };
        Some(Session {
            trigger,
            range,
            query: query.to_owned(),
        })
    }

    pub fn query(&self) -> Query<'_> {
        Query {
            trigger: self.trigger,
            text: &self.query,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, cursor: usize) -> Option<(Trigger, Range<usize>, String)> {
        Session::at(text, cursor).map(|s| (s.trigger, s.range, s.query))
    }

    #[test]
    fn a_command_name_is_the_whole_draft_until_a_space() {
        assert_eq!(at("/po", 3), Some((Trigger::Command, 0..3, "po".into())));
        assert_eq!(at("/", 1), Some((Trigger::Command, 0..1, String::new())));
        assert_eq!(at("/poll ", 6), None);
        assert_eq!(at("hi /po", 6), None);
    }

    #[test]
    fn a_mention_is_the_name_around_the_caret() {
        assert_eq!(at("hi @al", 6), Some((Trigger::Mention, 3..6, "al".into())));
        assert_eq!(
            at("hi @alice", 5),
            Some((Trigger::Mention, 3..9, "a".into())),
            "the query ends at the caret; a pick replaces the whole name"
        );
        assert_eq!(at("hi @", 4), Some((Trigger::Mention, 3..4, String::new())));
        assert_eq!(at("mail me@x.org", 13), None);
    }

    #[test]
    fn an_emoji_shortcode_needs_two_characters() {
        assert_eq!(at("ok :sm", 6), Some((Trigger::Emoji, 3..6, "sm".into())));
        assert_eq!(at("ok :s", 5), None);
        assert_eq!(at("12:30", 5), None, "not after a word");
    }

    #[test]
    fn nothing_is_suggested_in_a_code_block() {
        assert_eq!(at("```\nhi @al", 10), None);
        assert_eq!(at("```\nok :sm", 10), None);
        assert_eq!(
            at("```\nx\n```\nhi @al", 16),
            Some((Trigger::Mention, 13..16, "al".into())),
            "after it"
        );
    }

    #[test]
    fn plain_text_or_a_caret_out_of_range_opens_nothing() {
        assert_eq!(at("hello", 5), None);
        assert_eq!(at("", 0), None);
        assert_eq!(at("hi @al", 99), None);
    }
}
