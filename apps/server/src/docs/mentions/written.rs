//! Who wrote the names in a page: whoever made each a name.
//!
//! That's whoever wrote the newest of its letters and the `@`, or changed what's around it so that
//! it's a name since: `x@bob` isn't one, `@bobby` is another, and in a code block there are none.
//! So the text is taken back edit by edit, and it's looked at what stood there.
//!
//! An edit doesn't say what it took out, so that's unknown further back. Where it stood right beside
//! a name, whoever took it out may have made the name, and so may whoever else did something there:
//! only if everybody it can be is the same person it's known who wrote it. A code block of which something unknown was taken out isn't
//! noticed: whoever wrote the name counts then.

use std::ops::Range;

use yapp_domain::{DocEditPart, UserId, code_blocks};
use yapp_protocol::docs_live::DocEditedDto;

/// So much is done for the names of a page in one look, well under a second: nobody can write in it
/// meanwhile. Whoever's name isn't found by then was written by nobody known.
pub(super) const MOST_WORK: usize = 50_000_000;
/// The work of copying so many letters is one.
const COPIED: usize = 4;
/// And the work of looking for code blocks in one letter.
const READ: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Written {
    /// In one of the edits. `None` if it can't be known by whom.
    By(Option<UserId>),
    /// It was a name before them, with its last letter at this place.
    Before(usize, Doubt),
}

/// Who else may have made it a name, since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Doubt {
    None,
    One(UserId),
    Many,
}

impl Doubt {
    fn add(&mut self, user: Option<UserId>) {
        *self = match (*self, user) {
            (Doubt::None, Some(user)) => Doubt::One(user),
            (Doubt::One(one), Some(user)) if one == user => Doubt::One(one),
            _ => Doubt::Many,
        };
    }

    /// `user` made it a name, if nobody else can have.
    pub(super) fn leaves(self, user: Option<UserId>) -> Option<UserId> {
        user.filter(|user| self == Doubt::None || self == Doubt::One(*user))
    }
}

/// A name that's followed back.
struct Name {
    /// Which one it is of those asked for.
    ix: usize,
    at: Range<usize>,
    doubt: Doubt,
}

enum Stood {
    Name,
    No,
    Unknown,
}

/// One part of an edit, in the text after it.
struct Part {
    at: Range<usize>,
    /// How many letters came and went with it and those before it.
    added: usize,
    removed: usize,
}

/// Who wrote each of `names`, which are mentions in `text`, by their letters with the `@`. `edits`
/// are the newest, in order.
pub(super) fn written(
    text: &str,
    names: Vec<Range<usize>>,
    edits: &[DocEditedDto],
    mut work: usize,
) -> Vec<Written> {
    let mut found = vec![Written::By(None); names.len()];
    if names.is_empty() {
        return found;
    }
    let names = names.into_iter().enumerate();
    let mut left: Vec<Name> = names
        .map(|(ix, at)| Name {
            ix,
            at,
            doubt: Doubt::None,
        })
        .collect();
    // `None`: it's unknown what stood there.
    let mut now: Vec<Option<char>> = text.chars().map(Some).collect();
    let mut before = Vec::new();
    for edit in edits.iter().rev() {
        if left.is_empty() {
            return found;
        }
        let typed: usize = edit.edit.parts().iter().map(|part| part.text.len()).sum();
        let steps = now.len() / COPIED + edit.edit.parts().len() + typed + left.len();
        if !spend(&mut work, steps) {
            return found;
        }
        let parts = taken_back(edit.edit.parts(), &now, &mut before);
        std::mem::swap(&mut now, &mut before);
        let blocks = match touches_fence(edit.edit.parts(), &now, &mut work) {
            None => return found,
            Some(false) => Vec::new(),
            Some(true) if !spend(&mut work, now.len() * READ) => return found,
            Some(true) => code_in(&now),
        };
        left.retain_mut(|name| {
            let after = name.at.clone();
            let stood = match earlier(&parts, &name.at) {
                Some(at) => {
                    name.at = at;
                    stood(&now, &blocks, &name.at)
                }
                None => Stood::No,
            };
            match stood {
                Stood::Name => {}
                // By this edit, or by those that took out what isn't known.
                Stood::No => {
                    found[name.ix] = Written::By(name.doubt.leaves(edit.user_id));
                    return false;
                }
                // Each that did something there may have, not only the last one. `before` is the
                // text after this edit by now.
                Stood::Unknown => {
                    if is_beside(&parts, &before, &after) {
                        name.doubt.add(edit.user_id);
                    }
                }
            }
            true
        });
    }
    for name in left {
        found[name.ix] = Written::Before(name.at.end.saturating_sub(1), name.doubt);
    }
    found
}

fn spend(work: &mut usize, steps: usize) -> bool {
    let left = work.checked_sub(steps);
    *work = left.unwrap_or(0);
    left.is_some()
}

/// Leave in `before` what stood there before the edit of these `parts`, after which it's `now`.
fn taken_back(
    parts: &[DocEditPart],
    now: &[Option<char>],
    before: &mut Vec<Option<char>>,
) -> Vec<Part> {
    before.clear();
    // How far `now` is read.
    let mut read = 0;
    let (mut added, mut removed) = (0, 0);
    let mut there = Vec::with_capacity(parts.len());
    for part in parts {
        let start = (read + part.at.saturating_sub(before.len())).min(now.len());
        before.extend_from_slice(&now[read..start]);
        before.resize(before.len() + part.removed, None);
        read = (start + part.added()).min(now.len());
        added += read - start;
        removed += part.removed;
        there.push(Part {
            at: start..read,
            added,
            removed,
        });
    }
    before.extend_from_slice(&now[read..]);
    there
}

/// Where the letters at `at` were before the edit of these `parts`, if they all were there, one
/// after the other.
fn earlier(parts: &[Part], at: &Range<usize>) -> Option<Range<usize>> {
    let next = parts.partition_point(|part| part.at.end <= at.start);
    if parts.get(next).is_some_and(|part| part.at.start < at.end) {
        return None;
    }
    let (added, removed) = match next.checked_sub(1).map(|ix| &parts[ix]) {
        Some(part) => (part.added, part.removed),
        None => (0, 0),
    };
    let start = at.start + removed - added;
    Some(start..start + at.len())
}

/// Whether these `parts` may have changed what's a code block: something was put into or taken out
/// of a line with a backtick, or one was put in. `None` once there's no `work` left.
fn touches_fence(parts: &[DocEditPart], before: &[Option<char>], work: &mut usize) -> Option<bool> {
    // Up to where it was looked at, the end of a line: many parts may be in one long line.
    let mut seen = None;
    for part in parts {
        if part.text.contains('`') {
            return Some(true);
        }
        let (at, end) = (part.at.min(before.len()), part.end().min(before.len()));
        if seen.is_some_and(|seen| end <= seen) {
            continue;
        }
        let is_break = |c: &Option<char>| *c == Some('\n');
        let from = seen.map_or(0, |seen| at.min(seen + 1));
        let start = before[from..at].iter().rposition(is_break);
        let start = start.map_or(from, |n| from + n + 1);
        let stop = before[end..].iter().position(is_break);
        let stop = stop.map_or(before.len(), |n| end + n);
        // Also what was gone through to find its start.
        if !spend(work, stop - from) {
            return None;
        }
        if before[start..stop].contains(&Some('`')) {
            return Some(true);
        }
        seen = Some(stop);
    }
    Some(false)
}

/// Where code blocks are in `text`. What isn't known is taken for no part of a fence.
fn code_in(text: &[Option<char>]) -> Vec<Range<usize>> {
    let read: String = text.iter().map(|c| c.unwrap_or('\u{fffd}')).collect();
    let (mut bytes, mut chars) = (0, 0);
    let mut count = |to: usize| {
        chars += read[bytes..to].chars().count();
        bytes = to;
        chars
    };
    let blocks = code_blocks(&read).into_iter();
    blocks
        .map(|block| count(block.range.start)..count(block.range.end))
        .collect()
}

/// Whether one of these `parts` did something beside the name at `at` in the `text` after them:
/// in the unknown letters there or right at them, and on the right in the dots and hyphens too,
/// which are no part of the name if nothing goes on after them.
fn is_beside(parts: &[Part], text: &[Option<char>], at: &Range<usize>) -> bool {
    let left = text[..at.start].iter().rev();
    let left = at.start - left.take_while(|c| c.is_none()).count();
    let right = text[at.end..].iter();
    let right = right.take_while(|c| matches!(c, None | Some('.' | '-')));
    let right = at.end + right.count();
    let touches = |beside: Range<usize>| {
        let first = parts.partition_point(|part| part.at.end < beside.start);
        parts
            .get(first)
            .is_some_and(|part| part.at.start <= beside.end)
    };
    touches(left..at.start) || touches(at.end..right)
}

fn is_of_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Whether the name at `at` was one in `text`: as [`yapp_domain::mention_spans`] finds them.
fn stood(text: &[Option<char>], blocks: &[Range<usize>], at: &Range<usize>) -> Stood {
    let block = blocks.partition_point(|block| block.end <= at.start);
    if (blocks.get(block)).is_some_and(|block| block.contains(&at.start)) {
        return Stood::No;
    }
    let left = match at.start.checked_sub(1).map(|ix| text[ix]) {
        None => Stood::Name,
        Some(None) => Stood::Unknown,
        Some(Some(c)) if is_of_name(c) => Stood::No,
        Some(Some(_)) => Stood::Name,
    };
    // A full stop or a hyphen is only part of a name that goes on after it.
    let mut after = text[at.end..].iter();
    let right = match after.find(|c| !matches!(c, Some('.' | '-'))) {
        None => Stood::Name,
        Some(None) => Stood::Unknown,
        Some(Some(c)) if is_of_name(*c) => Stood::No,
        Some(Some(_)) => Stood::Name,
    };
    match (left, right) {
        (Stood::No, _) | (_, Stood::No) => Stood::No,
        (Stood::Unknown, _) | (_, Stood::Unknown) => Stood::Unknown,
        _ => Stood::Name,
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::{DocEdit, DocEditId, mention_spans};

    use super::*;

    /// Somebody's edit: at, how many go, what comes.
    type Made = (UserId, Vec<(usize, usize, &'static str)>);

    /// The text after `edits` to `was`, and who wrote each name in it.
    fn after(was: &str, edits: &[Made], work: usize) -> (String, Vec<Written>) {
        let mut text = was.to_owned();
        let mut made = Vec::new();
        for (user, parts) in edits {
            let part = |&(at, removed, text): &(usize, usize, &str)| DocEditPart {
                at,
                removed,
                text: text.to_owned(),
            };
            let edit = DocEdit::try_from(parts.iter().map(part).collect::<Vec<_>>()).unwrap();
            text = edit.apply(&text).unwrap();
            made.push(DocEditedDto {
                id: DocEditId::new(),
                number: made.len() as u64 + 1,
                user_id: Some(*user),
                edit,
            });
        }
        let spans = mention_spans(&text).map(|(at, _)| at);
        let chars = |to: usize| text[..to].chars().count();
        let names = spans.map(|at| chars(at.start)..chars(at.end)).collect();
        let who = written(&text, names, &made, work);
        (text, who)
    }

    /// Who wrote the only name there is after `edits` to `was`.
    fn who(was: &str, edits: &[Made]) -> Written {
        let (text, who) = after(was, edits, MOST_WORK);
        assert_eq!(who.len(), 1, "{text}");
        who[0]
    }

    fn two() -> (UserId, UserId) {
        (UserId::new(), UserId::new())
    }

    #[test]
    fn whoever_wrote_the_newest_letter_wrote_the_name() {
        let (mo, al) = two();
        assert_eq!(who("", &[(mo, vec![(0, 0, "é @bob")])]), by(mo));
        let at = [(mo, vec![(0, 0, "bob")]), (al, vec![(0, 0, "@")])];
        assert_eq!(who("", &at), by(al), "the @");
        let middle = [(mo, vec![(0, 0, "@bb")]), (al, vec![(2, 0, "o")])];
        assert_eq!(who("", &middle), by(al));
        let joined = [(mo, vec![(0, 0, "@b ob")]), (al, vec![(2, 1, "")])];
        assert_eq!(who("", &joined), by(al), "what was between them went");
    }

    fn by(user: UserId) -> Written {
        Written::By(Some(user))
    }

    #[test]
    fn what_is_written_beside_a_name_makes_it_no_other_ones() {
        let (mo, al) = two();
        let name = (mo, vec![(0, 0, "Ask @bob")]);
        for (at, text) in [
            (8, " please"),
            (8, ". Now"),
            (4, "for "),
            (0, "x\n"),
            (8, "..."),
        ] {
            let edits = [name.clone(), (al, vec![(at, 0, text)])];
            assert_eq!(who("", &edits), by(mo), "{text:?}");
        }
        // Nor what's put between it and what stood there.
        let edits = [(mo, vec![(0, 0, "@bob, so")]), (al, vec![(4, 0, " !")])];
        assert_eq!(who("", &edits), by(mo));
        assert_eq!(
            who("@bob", &[(al, vec![(4, 0, " please")])]),
            Written::Before(3, Doubt::None)
        );
    }

    #[test]
    fn whoever_makes_it_a_name_by_what_is_beside_it_wrote_it() {
        let (mo, al) = two();
        let apart = [(mo, vec![(0, 0, "@bobby")]), (al, vec![(4, 0, " ")])];
        assert_eq!(who("", &apart), by(al), "@bob by");
        let apart = [(mo, vec![(0, 0, "x@bob")]), (al, vec![(1, 0, " ")])];
        assert_eq!(who("", &apart), by(al), "x @bob");
        assert_eq!(who("@bobby", &[(al, vec![(4, 0, " ")])]), by(al));
    }

    #[test]
    fn what_was_taken_away_beside_a_name_leaves_only_one_who_did_all_of_it() {
        let (mo, al) = two();
        for (was, cut) in [
            ("@bobby", (4, 2, "")),
            ("x@bob", (0, 1, "")),
            ("@bob.x", (5, 1, "")),
        ] {
            let edits = [(mo, vec![(0, 0, was)]), (al, vec![cut])];
            assert_eq!(who("", &edits), Written::By(None), "{was}");
            let edits = [(mo, vec![(0, 0, was)]), (mo, vec![cut])];
            assert_eq!(who("", &edits), by(mo), "{was}: their own");
            let Written::Before(_, doubt) = who(was, &[(al, vec![cut])]) else {
                panic!("{was}: it was there");
            };
            assert_eq!(
                (doubt.leaves(Some(mo)), doubt.leaves(Some(al))),
                (None, Some(al))
            );
        }
    }

    /// Al cuts what's after the name away, and Mo a space before it.
    fn cut_and_space(mo: UserId, al: UserId) -> [Made; 2] {
        [(al, vec![(8, 2, "")]), (mo, vec![(3, 1, "")])]
    }

    #[test]
    fn whoever_takes_a_space_away_after_another_cut_it_didnt_make_the_name() {
        let (mo, al) = two();
        let [cut, space] = cut_and_space(mo, al);
        let edits = [(mo, vec![(0, 0, "hi  @bobby")]), cut, space];
        assert_eq!(who("", &edits), Written::By(None));
    }

    #[test]
    fn nor_did_they_if_it_was_there_before() {
        let (mo, al) = two();
        let Written::Before(_, doubt) = who("hi  @bobby", &cut_and_space(mo, al)) else {
            panic!("it was there");
        };
        assert_eq!(
            (doubt.leaves(Some(mo)), doubt.leaves(Some(al))),
            (None, None)
        );
    }

    #[test]
    fn nor_whoever_takes_away_what_another_put_for_a_letter() {
        let (mo, al) = two();
        let edits = [
            (mo, vec![(0, 0, "x@bob")]),
            (al, vec![(0, 1, " ")]),
            (mo, vec![(0, 1, "")]),
        ];
        assert_eq!(who("", &edits), Written::By(None));
    }

    #[test]
    fn who_writes_elsewhere_meanwhile_has_nothing_to_do_with_it() {
        let (mo, al) = two();
        let edits = [
            (mo, vec![(0, 0, "Now ask @bobby")]),
            (al, vec![(0, 3, "So")]),
            (mo, vec![(11, 2, "")]),
            (al, vec![(0, 2, "Then")]),
        ];
        assert_eq!(who("", &edits), by(mo));
    }

    #[test]
    fn a_code_block_that_ends_before_a_name_makes_it_one() {
        let (mo, al) = two();
        let code = (mo, vec![(0, 0, "```\nx\n@bob")]);
        let edits = [code.clone(), (al, vec![(6, 0, "```\n")])];
        assert_eq!(who("", &edits), by(al), "closed");
        let edits = [code.clone(), (al, vec![(0, 0, "a")])];
        assert_eq!(who("", &edits), by(al), "no fence any more");
        // What was taken out isn't known: it's whoever wrote it.
        assert_eq!(who("", &[code, (al, vec![(0, 4, "")])]), by(mo));
        let edits = [(mo, vec![(0, 0, "`a`\n@bob")]), (al, vec![(1, 0, "b")])];
        assert_eq!(who("", &edits), by(mo), "never one");
    }

    #[test]
    fn work_is_counted_by_the_parts_and_the_page_too() {
        let (mo, al) = two();
        // Two thousand parts an edit, again and again, and a name from before them.
        let was = "ab ".repeat(2_000) + "@bob";
        let many: Vec<_> = (0..2_000).map(|n| (n * 3, 1, "x")).collect();
        let edits: Vec<Made> = (0..50).map(|_| (al, many.clone())).collect();
        let (_, enough) = after(&was, &edits, MOST_WORK);
        assert_eq!(enough, [Written::Before(6_003, Doubt::None)]);
        let (_, short) = after(&was, &edits, 50 * 2 * 2_000);
        assert_eq!(short, [Written::By(None)], "each part counts");
        let one = [(mo, vec![(0, 0, "z")])];
        assert_eq!(after(&was, &one, was.len() / COPIED).1, [Written::By(None)]);
    }
}
