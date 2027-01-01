//! Mentions: `@username` in a message's text, outside its code blocks, names that
//! person. Matched where the text is read (the client, and the server for who follows a
//! thread), against the reader's own username, so nothing new is stored or sent.
//! Usernames are lowercase `[a-z0-9_.-]`; a mention may be typed in any case, and a
//! sentence's full stop after it doesn't count as part of the name.

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Each mention in `text`: its byte range (the `@` included, sentence punctuation after
/// it not) and the name as typed, in any case. An `@` right after a name character (as
/// in an e-mail address) isn't a mention, and nor is one in a code block: that's code.
pub fn mention_spans(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, &str)> {
    let code: Vec<_> = crate::code_blocks(text)
        .into_iter()
        .map(|b| b.range)
        .collect();
    text.match_indices('@').filter_map(move |(at, _)| {
        if code.iter().any(|block| block.contains(&at)) {
            return None;
        }
        if text[..at].chars().next_back().is_some_and(name_char) {
            return None;
        }
        let rest = &text[at + 1..];
        let end = rest.find(|c: char| !name_char(c)).unwrap_or(rest.len());
        let name = rest[..end].trim_end_matches(['.', '-']);
        (!name.is_empty()).then(|| (at..at + 1 + name.len(), name))
    })
}

/// The names `text` mentions, as typed.
fn mentioned(text: &str) -> impl Iterator<Item = &str> {
    mention_spans(text).map(|(_, name)| name)
}

/// Whether `text` mentions `username`.
pub fn mentions(text: &str, username: &str) -> bool {
    mentioned(text).any(|name| name.eq_ignore_ascii_case(username))
}

/// Whether `text` mentions the bot `username`: `@atlas-bot`, or that without the ending that every
/// bot gets.
pub fn mentions_bot(text: &str, username: &str) -> bool {
    let short = username.strip_suffix("-bot");
    mentions(text, username) || short.is_some_and(|name| mentions(text, name))
}

/// `text`, in which nobody is mentioned but `username`: the other names stay, without their `@`.
pub fn mentioning_only(text: &str, username: &str) -> String {
    let mut quiet = String::with_capacity(text.len());
    let mut from = 0;
    for (span, name) in mention_spans(text) {
        if name.eq_ignore_ascii_case(username) {
            continue;
        }
        // All that's before it: what's left of `@@ann` would be a mention again.
        quiet.push_str(text[from..span.start].trim_end_matches('@'));
        from = span.start + 1;
    }
    quiet.push_str(&text[from..]);
    quiet
}

/// The most names [`mentioned_names`] returns: a message naming more people than this
/// follows only the first ones into a thread.
pub const MAX_MENTIONED: usize = 50;

/// The usernames `text` mentions, lowercase, each once, in order, at most
/// [`MAX_MENTIONED`]: who the server follows into a thread (ADR-0015).
pub fn mentioned_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in mentioned(text) {
        let name = name.to_ascii_lowercase();
        if !names.contains(&name) {
            names.push(name);
        }
        if names.len() == MAX_MENTIONED {
            break;
        }
    }
    names
}

/// The name being typed after an `@` at the end of `before` (the text before the caret),
/// for suggesting people: `Some("")` right after the `@`.
pub fn mention_being_typed(before: &str) -> Option<&str> {
    let at = before.rfind('@')?;
    let typed = &before[at + 1..];
    let starts_word = !before[..at].chars().next_back().is_some_and(name_char);
    (starts_word && typed.chars().all(name_char)).then_some(typed)
}

/// The `@name` the cursor (a byte offset in `text`) is in or just after: the byte range
/// of all of it, `@` included and running on past the cursor to the name's end, and the
/// part typed before the cursor.
pub fn mention_at(text: &str, cursor: usize) -> Option<(std::ops::Range<usize>, &str)> {
    let typed = mention_being_typed(text.get(..cursor)?)?;
    let rest = text[cursor..].chars().take_while(|c| name_char(*c));
    let end = cursor + rest.map(char::len_utf8).sum::<usize>();
    Some((cursor - typed.len() - 1..end, typed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_inside_a_code_block_notifies_no_one() {
        let text = "@ann look:\n```\nssh @bob@host\nping @carol\n```\nthanks @dave";
        assert_eq!(mentioned_names(text), ["ann", "dave"]);
        assert!(!mentions(text, "bob") && !mentions(text, "carol"));
        assert!(mentions(text, "ann") && mentions(text, "dave"));
        assert!(
            !mentions("```\n@bob", "bob"),
            "a block never closed is code to the end"
        );
        assert!(!mentions("```bob\nx\n```", "bob"), "nor is a language");
        assert!(mentions("say ```@bob``` now", "bob"), "not a block: inline");
    }

    #[test]
    fn mentioned_names_are_lowercase_once_each_and_capped() {
        assert_eq!(
            mentioned_names("@Bob and @bob, @carol. not me@x.org"),
            ["bob", "carol"]
        );
        let many: String = (0..80).map(|i| format!("@u{i} ")).collect();
        let names = mentioned_names(&many);
        assert_eq!(names.len(), MAX_MENTIONED);
        assert_eq!(names[0], "u0");
    }

    #[test]
    fn only_one_person_stays_mentioned() {
        let quiet = |text| mentioning_only(text, "mira");
        assert_eq!(quiet("@Mira told @tom, @here."), "@Mira told tom, here.");
        assert_eq!(quiet("@@@tom and @@mira"), "tom and @@mira");
        assert_eq!(quiet("me@x.org @a@tom é @ann"), "me@x.org a@tom é ann");
        assert_eq!(quiet("```\n@tom\n```"), "```\n@tom\n```", "code is code");
        for text in ["@@tom", "@ @@tom@@ann @", "@tom@ann@", "\u{200b}@tom"] {
            assert_eq!(
                mentioned_names(&quiet(text)),
                Vec::<String>::new(),
                "{text}"
            );
        }
    }

    #[test]
    fn each_mention_is_found_where_it_stands() {
        let text = "hi @Alice, and @bob. mail me@x.org or @here!";
        let found: Vec<_> = mention_spans(text)
            .map(|(range, name)| (&text[range], name))
            .collect();
        assert_eq!(
            found,
            [("@Alice", "Alice"), ("@bob", "bob"), ("@here", "here")],
            "the full stop and the e-mail address left out"
        );
        assert_eq!(mention_spans("x@y @ @.").count(), 0);
        let text = "über @ann.";
        let (range, _) = mention_spans(text).next().unwrap();
        assert_eq!(&text[range], "@ann", "byte offsets past a wide character");
    }

    #[test]
    fn the_whole_name_around_the_cursor_is_replaced() {
        assert_eq!(mention_at("hi @al", 6), Some((3..6, "al")));
        assert_eq!(
            mention_at("hi @alice ok", 6),
            Some((3..9, "al")),
            "past the cursor"
        );
        assert_eq!(mention_at("@", 1), Some((0..1, "")));
        assert_eq!(mention_at("é @bø", 6), None, "not a name character");
        assert_eq!(mention_at("hi @al", 2), None);
        assert_eq!(mention_at("hi @al", 99), None, "a cursor off the end");
        assert_eq!(mention_at("é", 1), None, "a cursor inside a character");
    }

    #[test]
    fn a_mention_is_at_and_the_whole_name() {
        assert!(mentions("@alice hi", "alice"));
        assert!(mentions("hi @Alice!", "alice"), "any case");
        assert!(
            mentions("thanks, @alice.", "alice"),
            "a full stop ends the sentence"
        );
        assert!(mentions("(@alice)", "alice"));
        assert!(mentions("@bob @alice", "alice"));
        assert!(mentions("ping @a.b", "a.b"), "dots inside a name");
        assert!(!mentions("@alicex", "alice"), "another name");
        assert!(!mentions("@ali", "alice"));
        assert!(
            !mentions("mail alice@example.org", "example.org"),
            "an address"
        );
        assert!(!mentions("alice", "alice"), "no @");
        assert!(!mentions("@", "alice"));
    }

    #[test]
    fn the_name_after_a_trailing_at_is_being_typed() {
        assert_eq!(mention_being_typed("hey @"), Some(""));
        assert_eq!(mention_being_typed("hey @Al"), Some("Al"));
        assert_eq!(mention_being_typed("@bo"), Some("bo"));
        assert_eq!(mention_being_typed("hey @al "), None, "finished");
        assert_eq!(mention_being_typed("mail me@ex"), None, "an address");
        assert_eq!(mention_being_typed("hey"), None);
    }
}
