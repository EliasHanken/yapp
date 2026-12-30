//! Changing a doc by what it says (docs/plans/2026-12-29-agents-server.md, "Changing a page"): for an
//! agent, which reads a page, thinks for a while, and then names the words it means. Nothing is
//! said by its place. They're looked for in the text as it is when it's the change's turn, so what
//! somebody typed meanwhile stays, and words that aren't there any more change nothing.

use std::collections::HashSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::doc_edit::{DocEdit, DocEditError};
use crate::mention::mention_spans;

/// Most changes made at once.
pub const MAX_DOC_CHANGES: usize = 20;
/// What they may weigh together, in bytes: the words looked for too.
pub const MAX_DOC_CHANGES_BYTES: usize = 20 * 1024;
/// The longest proof of a task.
pub const MAX_PROOF_CHARS: usize = 200;
/// So many places are named when words aren't found, each cut to so many characters.
const NEAR: usize = 3;
const NEAR_CHARS: usize = 300;
/// So many of the words looked for are compared with each line.
const COMPARED: usize = 64;

/// One change to what a doc says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum DocChange {
    /// `old`, which stands there exactly once, becomes `new`.
    Replace { old: String, new: String },
    /// `text` on lines of its own at the end.
    Append { text: String },
    /// An open task that names nobody at its end gets the name of whoever takes it.
    Take { task: String },
    /// An open task of one's own, or nobody's, is done. `proof` stands behind it, such as a test's
    /// name.
    Tick {
        task: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proof: Option<String>,
    },
}

/// Why changes weren't made. `nth` of them, from 1, is the one it's about; none was made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DocChangeError {
    #[error("send 1 to {MAX_DOC_CHANGES} changes, of {MAX_DOC_CHANGES_BYTES} bytes together")]
    HowMany,
    #[error("change {nth}: {why}")]
    Unclear { nth: usize, why: &'static str },
    #[error(
        "change {nth}: {} Nothing was changed: read the page again", match .twice {
            true => "these words stand there more than once, so say more of what's around them.",
            false => "these words aren't there, or not any more.",
        }
    )]
    Words {
        nth: usize,
        twice: bool,
        /// What was looked for.
        words: String,
    },
    #[error("change {nth}: @{by} has this task. Nothing was changed")]
    Taken { nth: usize, by: String },
    #[error(transparent)]
    Edit(#[from] DocEditError),
}

impl DocChange {
    /// What it weighs, in bytes, and how much of that it puts there.
    fn bytes(&self) -> (usize, usize) {
        match self {
            DocChange::Replace { old, new } => (old.len() + new.len(), new.len()),
            DocChange::Append { text } => (text.len(), text.len()),
            DocChange::Take { task } => (task.len(), 0),
            DocChange::Tick { task, proof } => {
                let proof = proof.as_ref().map_or(0, String::len);
                (task.len() + proof, proof)
            }
        }
    }

    /// What's wrong with it, whatever the page says.
    fn unclear(&self) -> Option<&'static str> {
        let one_line = |text: &str| !text.trim().is_empty() && !text.trim().contains('\n');
        match self {
            DocChange::Replace { old, .. } if old.trim().is_empty() => {
                Some("old: the words that stand there now")
            }
            DocChange::Append { text } if text.trim().is_empty() => Some("text: what to add"),
            DocChange::Take { task } | DocChange::Tick { task, .. } if !one_line(task) => {
                Some("task: its words, on one line")
            }
            DocChange::Tick { proof: Some(p), .. }
                if !one_line(p) || p.trim().chars().count() > MAX_PROOF_CHARS =>
            {
                Some("proof: at most 200 characters on one line")
            }
            _ => None,
        }
    }
}

/// Whether `changes` may be asked for at all, and how many bytes they put there.
pub fn check_changes(changes: &[DocChange]) -> Result<usize, DocChangeError> {
    let bytes = |(all, put): (usize, usize), change: &DocChange| {
        let (more, puts) = change.bytes();
        (all.saturating_add(more), put.saturating_add(puts))
    };
    let (all, puts) = changes.iter().fold((0, 0), bytes);
    if changes.is_empty() || changes.len() > MAX_DOC_CHANGES || all > MAX_DOC_CHANGES_BYTES {
        return Err(DocChangeError::HowMany);
    }
    let unclear = changes.iter().map(DocChange::unclear).enumerate();
    for (n, why) in unclear {
        if let Some(why) = why {
            return Err(DocChangeError::Unclear { nth: n + 1, why });
        }
    }
    Ok(puts)
}

/// The edit that makes `changes`, each on what the one before leaves, of `text`, for whoever goes by
/// the username `by`. All of them or none. The caller asks [`check_changes`] first, and
/// whether what comes out may be a doc's text.
pub fn change_doc(text: &str, changes: &[DocChange], by: &str) -> Result<DocEdit, DocChangeError> {
    let (mut text, mut all) = (text.to_owned(), DocEdit::default());
    for (n, change) in changes.iter().enumerate() {
        let edit = one(&text, change, by, n + 1)?;
        text = edit.apply(&text)?;
        all = all.then(&edit);
    }
    Ok(all)
}

fn one(text: &str, change: &DocChange, by: &str, nth: usize) -> Result<DocEdit, DocChangeError> {
    match change {
        DocChange::Replace { old, new } => {
            let (old, new) = (old.replace("\r\n", "\n"), new.replace("\r\n", "\n"));
            let at = only_place(text, &old).map_err(|twice| DocChangeError::Words {
                nth,
                twice,
                words: old.clone(),
            })?;
            Ok(replacing(text, at..at + old.len(), &new))
        }
        DocChange::Append { text: more } => {
            let more = more.replace("\r\n", "\n");
            let apart = match text.is_empty() || text.ends_with('\n') {
                true => "",
                false => "\n",
            };
            let end = text.len();
            Ok(replacing(text, end..end, &format!("{apart}{more}")))
        }
        DocChange::Take { task } => {
            let task = open_task(text, task, nth)?;
            match task.has {
                Some(name) if name.eq_ignore_ascii_case(by) => Ok(DocEdit::default()),
                Some(name) => Err(DocChangeError::Taken { nth, by: name }),
                None => {
                    let end = task.words.end;
                    Ok(replacing(text, end..end, &format!(" @{by}")))
                }
            }
        }
        DocChange::Tick { task, proof } => {
            let task = open_task(text, task, nth)?;
            if let Some(name) = task.has.filter(|name| !name.eq_ignore_ascii_case(by)) {
                return Err(DocChangeError::Taken { nth, by: name });
            }
            let ticked = replacing(text, task.tick, "x");
            let proof = proof.as_deref().map(|proof| format!(" ({})", proof.trim()));
            // One character for another, so its end is where it was.
            let end = task.words.end;
            Ok(ticked.then(&replacing(text, end..end, &proof.unwrap_or_default())))
        }
    }
}

/// What makes `new` of `range` of `text`, in bytes. What both begin or end with stays, so that
/// comments and cursors there do too.
fn replacing(text: &str, range: Range<usize>, new: &str) -> DocEdit {
    let old = &text[range.clone()];
    let edit = DocEdit::spanning(old, new);
    let before = text[..range.start].chars().count();
    match edit.parts() {
        [part] => DocEdit::replacing(before + part.at, part.removed, part.text.clone()),
        _ => DocEdit::default(),
    }
}

/// Where `words` stand in `text`, in bytes. `Err` says whether it's more than once.
fn only_place(text: &str, words: &str) -> Result<usize, bool> {
    let at = text.find(words).ok_or(false)?;
    // Also one that begins inside the first.
    let next = at + words.chars().next().map_or(1, char::len_utf8);
    match text.get(next..).is_some_and(|rest| rest.contains(words)) {
        true => Err(true),
        false => Ok(at),
    }
}

/// An open task: `- [ ] words`.
struct Task {
    /// The space between its brackets, in bytes.
    tick: Range<usize>,
    /// Its words, the name at the end too.
    words: Range<usize>,
    /// Whose name stands last.
    has: Option<String>,
}

/// The one open task in `text` that says `task`, with or without the name at its end.
fn open_task(text: &str, task: &str, nth: usize) -> Result<Task, DocChangeError> {
    let task = task.trim();
    let code = crate::code_blocks(text);
    let mut found: Option<Task> = None;
    let mut start = 0;
    for line in text.split('\n') {
        let at = start;
        start += line.len() + 1;
        let mark = line.trim_start();
        let marked = ["- [ ] ", "* [ ] ", "+ [ ] "];
        let Some(words) = marked.iter().find_map(|m| mark.strip_prefix(m)) else {
            continue;
        };
        if code.iter().any(|block| block.range.contains(&at)) {
            continue;
        }
        let tick = at + (line.len() - mark.len()) + 3;
        let begins = at + line.len() - words.trim_start().len();
        let words = words.trim();
        let last = mention_spans(words)
            .last()
            .filter(|(at, _)| at.end == words.len() && at.start > 0);
        let without = last
            .as_ref()
            .map_or(words, |(at, _)| words[..at.start].trim_end());
        if words != task && without != task {
            continue;
        }
        if found.is_some() {
            return Err(DocChangeError::Words {
                nth,
                twice: true,
                words: task.to_owned(),
            });
        }
        found = Some(Task {
            tick: tick..tick + 1,
            words: begins..begins + words.len(),
            has: last.map(|(_, name)| name.to_owned()),
        });
    }
    found.ok_or_else(|| DocChangeError::Words {
        nth,
        twice: false,
        words: task.to_owned(),
    })
}

/// The lines of `text` that come nearest to `words`, the nearest first: those with the most of its
/// words, for whoever looked for them in vain. Long ones are cut.
pub fn nearest(text: &str, words: &str) -> Vec<String> {
    fn split(line: &str) -> impl Iterator<Item = &str> {
        line.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
    }
    let asked: HashSet<&str> = split(words).take(COMPARED).collect();
    let mut lines: Vec<(usize, &str)> = Vec::new();
    for line in text.split('\n') {
        let has: HashSet<&str> = split(line).filter(|word| asked.contains(word)).collect();
        if !has.is_empty() {
            lines.push((has.len(), line.trim()));
        }
    }
    // Of as many, the first in the page: the order stays.
    lines.sort_by_key(|(has, _)| std::cmp::Reverse(*has));
    let lines = lines.into_iter().take(NEAR);
    lines
        .map(|(_, line)| line.chars().take(NEAR_CHARS).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = "# Checkout\n\n- [ ] Write the tests\n- [ ] Colours @mira\n- [x] Look\n";

    fn replace(old: &str, new: &str) -> DocChange {
        DocChange::Replace {
            old: old.into(),
            new: new.into(),
        }
    }

    fn take(task: &str) -> DocChange {
        DocChange::Take { task: task.into() }
    }

    fn tick(task: &str, proof: Option<&str>) -> DocChange {
        DocChange::Tick {
            task: task.into(),
            proof: proof.map(str::to_owned),
        }
    }

    fn changed(text: &str, changes: &[DocChange]) -> Result<String, DocChangeError> {
        check_changes(changes)?;
        Ok(change_doc(text, changes, "atlas")?.apply(text)?)
    }

    #[test]
    fn words_that_stand_there_once_are_replaced() {
        let now = changed(PLAN, &[replace("# Checkout", "# Checkout, v2")]).unwrap();
        assert!(now.starts_with("# Checkout, v2\n\n- [ ] Write"));
        // Over several lines, with letters of several bytes around them.
        assert_eq!(
            changed("Ä 👍🏽\nö\nend", &[replace("👍🏽\nö", "é")]).unwrap(),
            "Ä é\nend"
        );
        // Only what differs goes.
        let edit = change_doc(
            "one two three",
            &[replace("one two three", "one 2 three")],
            "a",
        );
        assert_eq!(edit.unwrap(), DocEdit::replacing(4, 3, "2"));
    }

    #[test]
    fn words_that_arent_there_or_stand_twice_change_nothing() {
        let words = |text: &str, old: &str| changed(text, &[replace(old, "x")]).unwrap_err();
        for (text, old, is_twice) in [
            (PLAN, "Write the test ", false),
            (PLAN, "[ ]", true),
            ("aaa", "aa", true),
            ("", "a", false),
        ] {
            assert!(
                matches!(words(text, old), DocChangeError::Words { nth: 1, twice, .. } if twice == is_twice),
                "{old:?}"
            );
        }
    }

    #[test]
    fn changes_come_one_after_the_other_and_all_or_none() {
        let two = [replace("Write the tests", "Write them"), take("Write them")];
        let now = changed(PLAN, &two).unwrap();
        assert!(now.contains("- [ ] Write them @atlas\n"));
        let one_is_bad = [take("Write the tests"), replace("nowhere", "x")];
        assert!(matches!(
            changed(PLAN, &one_is_bad),
            Err(DocChangeError::Words { nth: 2, .. })
        ));
    }

    #[test]
    fn whats_added_stands_on_lines_of_its_own() {
        let add = |text: &str| DocChange::Append { text: text.into() };
        assert_eq!(changed("", &[add("a")]).unwrap(), "a");
        assert_eq!(changed("a", &[add("b")]).unwrap(), "a\nb");
        assert_eq!(
            changed("a\n", &[add("b\r\n"), add("c")]).unwrap(),
            "a\nb\nc"
        );
    }

    #[test]
    fn a_task_is_taken_once() {
        let now = changed(PLAN, &[take("Write the tests")]).unwrap();
        assert!(now.contains("- [ ] Write the tests @atlas\n"));
        assert_eq!(changed(&now, &[take("Write the tests")]).unwrap(), now);
        let forge = change_doc(&now, &[take("Write the tests")], "forge");
        let by = "atlas".to_owned();
        assert_eq!(forge.unwrap_err(), DocChangeError::Taken { nth: 1, by });
        let by = "mira".to_owned();
        let taken = Err(DocChangeError::Taken { nth: 1, by });
        assert_eq!(changed(PLAN, &[take("Colours")]), taken);
        assert_eq!(changed(PLAN, &[take("Colours @mira")]), taken);
        // Done, or in a code block: no open task.
        for text in [PLAN, "```\n- [ ] Look\n```"] {
            assert!(matches!(
                changed(text, &[take("Look")]),
                Err(DocChangeError::Words { twice: false, .. })
            ));
        }
        assert!(matches!(
            changed("- [ ] a\n- [ ] a", &[take("a")]),
            Err(DocChangeError::Words { twice: true, .. })
        ));
        // A name in the middle isn't whose it is.
        let ask = changed("  * [ ] Ask @mira first  ", &[take("Ask @mira first")]);
        assert_eq!(ask.unwrap(), "  * [ ] Ask @mira first @atlas  ");
    }

    #[test]
    fn a_task_is_ticked_with_its_proof() {
        let all = [
            take("Write the tests"),
            tick("Write the tests", Some(" checkout::pays ")),
        ];
        let now = changed(PLAN, &all).unwrap();
        assert!(now.contains("- [x] Write the tests @atlas (checkout::pays)\n"));
        assert!(changed(PLAN, &[tick("Write the tests", None)]).is_ok());
        assert!(matches!(
            changed(PLAN, &[tick("Colours", None)]),
            Err(DocChangeError::Taken { .. })
        ));
    }

    #[test]
    fn whats_unclear_or_too_much_is_refused_before_anything() {
        let add = |n: usize| DocChange::Append {
            text: "a".repeat(n),
        };
        assert_eq!(check_changes(&[add(3), take("b")]), Ok(3));
        assert_eq!(check_changes(&[]), Err(DocChangeError::HowMany));
        for many in [vec![add(1); 21], vec![add(MAX_DOC_CHANGES_BYTES + 1)]] {
            assert_eq!(check_changes(&many), Err(DocChangeError::HowMany));
        }
        for one in [
            replace("", "x"),
            replace(" \n", "x"),
            add(0),
            take("a\nb"),
            tick("a", Some("b\nc")),
            tick("a", Some(&"b".repeat(MAX_PROOF_CHARS + 1))),
        ] {
            let why = check_changes(&[take("a"), one]).unwrap_err();
            assert!(matches!(why, DocChangeError::Unclear { nth: 2, .. }));
        }
    }

    #[test]
    fn the_nearest_lines_are_named() {
        assert_eq!(
            nearest(PLAN, "Write all the tests"),
            ["- [ ] Write the tests"]
        );
        assert!(nearest(PLAN, "?").is_empty());
        let long = "tests ".repeat(500);
        assert_eq!(nearest(&long, "tests")[0].chars().count(), NEAR_CHARS);
        assert_eq!(nearest("a b\na\nb\na b c", "a b"), ["a b", "a b c", "a"]);
    }
}
