//! Typing together in a doc (docs/plans/2026-12-27-docs.md, "An edit"): what an edit is, and the
//! one rule for moving an edit past another that was made on the same text. The server and every
//! app use the same functions, so all of them end with the same text.
//!
//! **Positions are counted in Unicode scalar values** (Rust's `char`), as a doc's limits are. A
//! position never falls inside a character's bytes, so no edit can leave text that isn't text.
//! What people see as one emoji may be several (`👍🏽` is two, a family is up to seven): an app
//! steps over them as one, and an edit in between is allowed and harms nobody.
//!
//! **An edit has one form.** Its parts stand in order, none touches the next, and none does
//! nothing. Two forms of one edit could be moved differently, so every way to make a
//! [`DocEdit`], and reading one from the wire, ends in that form.
//!
//! **Where two insert at one place**, what the server got later stands in front of what it had.
//! Someone who types on is then never cut in two: their next letter comes right behind their
//! last one, and the other's text is behind both. The other way round, the other's text would
//! end up between two of their letters.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::doc::{MAX_DOC_CHARS, MAX_DOC_LINES};
use crate::text::has_hidden_characters;

/// Most parts in an edit that's sent.
pub const MAX_DOC_EDIT_PARTS: usize = 2_000;

/// One part of an edit: `removed` characters from `at` on go, and `text` stands there.
/// Positions are those of the text before the whole edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocEditPart {
    pub at: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub removed: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde asks with a reference
fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl DocEditPart {
    /// Where the characters it removes end.
    pub fn end(&self) -> usize {
        self.at.saturating_add(self.removed)
    }

    /// How many characters it puts there.
    pub fn added(&self) -> usize {
        self.text.chars().count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DocEditError {
    #[error("the parts of an edit stand in order, and none over another")]
    OutOfOrder,
    #[error("an edit is at most {MAX_DOC_EDIT_PARTS} parts")]
    TooManyParts,
    #[error("an edit is within {MAX_DOC_CHARS} characters, and adds at most as many")]
    TooLong,
    #[error("the edit is for a longer text")]
    OutsideText,
    #[error("a doc is at most {MAX_DOC_CHARS} characters")]
    DocTooLong,
    #[error("a doc is at most {MAX_DOC_LINES} lines")]
    TooManyLines,
    #[error("a doc can't contain hidden characters")]
    Hidden,
}

/// "Replace these characters with this text", at one place or several. See the module for how
/// positions are counted and which of two stands first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<DocEditPart>", into = "Vec<DocEditPart>")]
pub struct DocEdit(Vec<DocEditPart>);

impl From<DocEdit> for Vec<DocEditPart> {
    fn from(edit: DocEdit) -> Self {
        edit.0
    }
}

impl TryFrom<Vec<DocEditPart>> for DocEdit {
    type Error = DocEditError;

    /// Parts in order, that may touch. Refuses what's over the limits.
    fn try_from(parts: Vec<DocEditPart>) -> Result<DocEdit, DocEditError> {
        if parts.len() > MAX_DOC_EDIT_PARTS {
            return Err(DocEditError::TooManyParts);
        }
        let mut made = Building::default();
        let mut added = 0;
        for part in parts {
            // Before anything is counted with them: they may be any number.
            if part.at > MAX_DOC_CHARS || part.removed > MAX_DOC_CHARS - part.at {
                return Err(DocEditError::TooLong);
            }
            let gap = part.at.checked_sub(made.at);
            made.keep(gap.ok_or(DocEditError::OutOfOrder)?);
            added += part.added();
            made.put(&part.text);
            made.drop(part.removed);
        }
        match added > MAX_DOC_CHARS {
            true => Err(DocEditError::TooLong),
            false => Ok(made.done()),
        }
    }
}

impl DocEdit {
    /// `removed` characters from `at` on, replaced with `text`.
    pub fn replacing(at: usize, removed: usize, text: impl Into<String>) -> DocEdit {
        let part = DocEditPart {
            at,
            removed,
            text: text.into(),
        };
        match part.removed == 0 && part.text.is_empty() {
            true => DocEdit::default(),
            false => DocEdit(vec![part]),
        }
    }

    /// What makes `new` of `old`, line by line: lines that are in both stay, so what someone
    /// else is doing to them isn't undone. Where lines differ, only what differs in them goes.
    pub fn between(old: &str, new: &str) -> DocEdit {
        let (old, new): (Vec<&str>, Vec<&str>) = (lines(old), lines(new));
        let same = |(a, b): &(&&str, &&str)| a == b;
        let start = old.iter().zip(&new).take_while(same).count();
        let (old_rest, new_rest) = (&old[start..], &new[start..]);
        let back = old_rest.iter().rev().zip(new_rest.iter().rev());
        let end = back.take_while(same).count();
        let (old_rest, new_rest) = (
            &old_rest[..old_rest.len() - end],
            &new_rest[..new_rest.len() - end],
        );
        let mut made = Building::default();
        made.keep(old[..start].iter().map(|l| l.chars().count()).sum());
        let (mut i, mut j) = (0, 0);
        for (next_i, next_j) in lines_in_both(old_rest, new_rest) {
            made.change(&old_rest[i..next_i].concat(), &new_rest[j..next_j].concat());
            made.keep(old_rest[next_i].chars().count());
            (i, j) = (next_i + 1, next_j + 1);
        }
        made.change(&old_rest[i..].concat(), &new_rest[j..].concat());
        made.done()
    }

    /// What makes `new` of `old`: one part, from the first character that differs to the last.
    pub(crate) fn spanning(old: &str, new: &str) -> DocEdit {
        let same = |(a, b): &(char, char)| a == b;
        let start = old.chars().zip(new.chars()).take_while(same).count();
        let (old_len, new_len) = (old.chars().count(), new.chars().count());
        let room = old_len.min(new_len) - start;
        let back = old.chars().rev().zip(new.chars().rev());
        let end = back.take(room).take_while(same).count();
        let text: String = (new.chars().skip(start))
            .take(new_len - start - end)
            .collect();
        DocEdit::replacing(start, old_len - start - end, text)
    }

    /// In order; none touches the next, and none does nothing.
    pub fn parts(&self) -> &[DocEditPart] {
        &self.0
    }

    /// It changes nothing.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// It may be sent as one: it's within the limits of what's read from the wire.
    pub fn fits(&self) -> bool {
        let added: usize = self.0.iter().map(DocEditPart::added).sum();
        self.0.len() <= MAX_DOC_EDIT_PARTS
            && added <= MAX_DOC_CHARS
            && self.0.last().is_none_or(|p| p.end() <= MAX_DOC_CHARS)
    }

    /// `text` with the edit in it. Whether what comes out is still a doc's text is for whoever
    /// keeps it to ask.
    pub fn apply(&self, text: &str) -> Result<String, DocEditError> {
        let mut out = String::with_capacity(text.len());
        let mut rest = Chars::of(text);
        let mut at = 0;
        for part in &self.0 {
            let kept = part.at.checked_sub(at).ok_or(DocEditError::OutOfOrder)?;
            out.push_str(rest.take(kept).ok_or(DocEditError::OutsideText)?);
            out.push_str(&part.text);
            rest.take(part.removed).ok_or(DocEditError::OutsideText)?;
            at = part.end();
        }
        out.push_str(rest.0);
        Ok(out)
    }

    /// [`Self::apply`], if what comes out may be a doc's text: within its limits, and with
    /// nothing hidden on the lines this edit is on. Spaces at the ends of lines stay, unlike in
    /// a [`crate::DocText`]: someone is writing there. A tab is hidden, so write four spaces.
    pub fn apply_to_doc(&self, text: &str) -> Result<String, DocEditError> {
        let new = self.apply(text)?;
        if new.chars().count() > MAX_DOC_CHARS {
            return Err(DocEditError::DocTooLong);
        }
        if new.matches('\n').count() >= MAX_DOC_LINES {
            return Err(DocEditError::TooManyLines);
        }
        let mut rest = Chars::of(&new);
        let (mut old, mut start) = (0, 0);
        // Where the first line begins that wasn't looked at: many parts may be on one, and
        // looking at a long line for each of them would take seconds.
        let mut unseen = 0;
        for part in &self.0 {
            // Bytes, of the new text.
            start += rest.take(part.at - old).map_or(0, str::len);
            old = part.end();
            let end = start + part.text.len();
            if end >= unseen {
                let before = new.get(unseen..start).and_then(|text| text.rfind('\n'));
                let line_start = before.map_or(unseen, |i| unseen + i + 1);
                let line_end = new[end..].find('\n').map_or(new.len(), |i| end + i);
                let mut lines = new[line_start..line_end].split('\n');
                if lines.any(has_hidden_characters) {
                    return Err(DocEditError::Hidden);
                }
                unseen = line_end + 1;
            }
            rest.take(part.added());
            start = end;
        }
        Ok(new)
    }

    /// The edit that takes this one back, on the text it leaves. `before` is the text it was
    /// made on.
    pub fn undoing(&self, before: &str) -> Result<DocEdit, DocEditError> {
        let mut made = Building::default();
        let mut rest = Chars::of(before);
        let mut at = 0;
        for part in &self.0 {
            let kept = part.at.checked_sub(at).ok_or(DocEditError::OutOfOrder)?;
            rest.take(kept).ok_or(DocEditError::OutsideText)?;
            made.keep(kept);
            made.put(rest.take(part.removed).ok_or(DocEditError::OutsideText)?);
            made.drop(part.added());
            at = part.end();
        }
        Ok(made.done())
    }

    /// This edit and then `next`, which was made on the text this one leaves, as one.
    pub fn then(&self, next: &DocEdit) -> DocEdit {
        let mut made = Building::default();
        let (mut first, mut second) = (Steps::of(self), Steps::of(next));
        loop {
            match (first.next(), second.next()) {
                (Step::Drop(n), _) => {
                    made.drop(n);
                    first.pass(n);
                }
                (_, Step::Put(text)) => {
                    made.put(text);
                    second.pass_put();
                }
                (Step::Rest, Step::Rest) => return made.done(),
                (Step::Put(text), on) => {
                    // What the second keeps or drops of the first's own text.
                    let have = text.chars().count();
                    let n = on.len().map_or(have, |len| len.min(have));
                    if !matches!(on, Step::Drop(_)) {
                        made.put(Chars::of(text).take(n).unwrap_or(text));
                    }
                    first.pass_some_put(n);
                    second.pass(n);
                }
                (kept, on) => {
                    let n = shorter(kept, on);
                    match on {
                        Step::Drop(_) => made.drop(n),
                        _ => made.keep(n),
                    }
                    first.pass(n);
                    second.pass(n);
                }
            }
        }
    }

    /// This edit for the text that `earlier` leaves. Both were made on the same text, and the
    /// server had `earlier` first: so where both insert at one place, this one's text is in front.
    ///
    /// For an own edit that waits while another's comes in.
    #[must_use]
    pub fn moved_past(&self, earlier: &DocEdit) -> DocEdit {
        self.moved(earlier, true)
    }

    /// This edit for a text that has `later` already. Both were made on the same text, and the
    /// server had this one first, or will.
    ///
    /// For another's edit that comes in where an own one waits: this is what to show.
    #[must_use]
    pub fn moved_under(&self, later: &DocEdit) -> DocEdit {
        self.moved(later, false)
    }

    /// Two edits made on the same text, each moved past the other: `earlier` for the text that
    /// has `later`, and `later` for the text that has `earlier`. Either way round, the text is
    /// the same in the end.
    pub fn past_each_other(earlier: &DocEdit, later: &DocEdit) -> (DocEdit, DocEdit) {
        (earlier.moved_under(later), later.moved_past(earlier))
    }

    fn moved(&self, other: &DocEdit, in_front: bool) -> DocEdit {
        let mut made = Building::default();
        let (mut mine, mut theirs) = (Steps::of(self), Steps::of(other));
        loop {
            match (mine.next(), theirs.next()) {
                (Step::Put(text), on) if in_front || !matches!(on, Step::Put(_)) => {
                    made.put(text);
                    mine.pass_put();
                }
                (_, Step::Put(text)) => {
                    made.keep(text.chars().count());
                    theirs.pass_put();
                }
                (Step::Rest, _) => return made.done(),
                (own, on) => {
                    let n = shorter(own, on);
                    match (own, on) {
                        // Gone already.
                        (_, Step::Drop(_)) => {}
                        (Step::Drop(_), _) => made.drop(n),
                        _ => made.keep(n),
                    }
                    mine.pass(n);
                    theirs.pass(n);
                }
            }
        }
    }

    /// Where a place in the text is after this edit. In a stretch that's gone, it's behind what
    /// replaced it. What's inserted right at the place goes behind it with [`Stays::Before`], and
    /// in front of it with [`Stays::After`].
    pub fn place(&self, at: usize, stays: Stays) -> usize {
        // How much is there now, up to what's looked at.
        let (mut old, mut new) = (0, 0);
        for part in &self.0 {
            if part.at > at || (part.at == at && stays == Stays::Before) {
                break;
            }
            new += part.at - old + part.added();
            old = part.end();
            if old >= at {
                return new;
            }
        }
        new + (at - old)
    }

    /// Where the letter at `at` in the text after this edit was before it: `None` if it's one this
    /// edit put in.
    pub fn before(&self, at: usize) -> Option<usize> {
        let (mut old, mut new) = (0, 0);
        for part in &self.0 {
            let start = new + (part.at - old);
            if at < start {
                break;
            }
            if at < start + part.added() {
                return None;
            }
            (old, new) = (part.end(), start + part.added());
        }
        Some(old + (at - new))
    }

    /// Where a stretch of text is after this edit: a selection, or the words a comment is about.
    /// It never grows by what's put at its ends. A replacement within it stays part of it. It's
    /// empty once all of it is gone; one that was empty is moved as a place.
    pub fn stretch(&self, of: Range<usize>) -> Range<usize> {
        if of.start >= of.end {
            let at = self.place(of.start, Stays::Before);
            return at..at;
        }
        let replaces_its_start =
            |part: &DocEditPart| part.at == of.start && part.removed > 0 && part.end() <= of.end;
        let stays = match self.0.iter().any(replaces_its_start) {
            true => Stays::Before,
            false => Stays::After,
        };
        let start = self.place(of.start, stays);
        start..self.place(of.end, Stays::Before).max(start)
    }

    /// As several that may be sent one after the other, if it has too many parts for one: each
    /// is made on the text the one before it leaves.
    pub fn in_sendable_pieces(self) -> Vec<DocEdit> {
        // From the end of the text, so that none moves what's still to come.
        let pieces = self.0.rchunks(MAX_DOC_EDIT_PARTS);
        pieces.map(|parts| DocEdit(parts.to_vec())).collect()
    }
}

/// Move what somebody can take back past an edit of someone else. `undo` is their own edits
/// taken back ([`DocEdit::undoing`]), the newest last: that one was made on the same text as
/// `theirs`, and each other on the text the one after it leaves. What's empty after it goes.
pub fn move_undo_past(undo: &mut Vec<DocEdit>, theirs: &DocEdit) {
    let mut theirs = theirs.clone();
    for own in undo.iter_mut().rev() {
        let (after, moved) = DocEdit::past_each_other(&theirs, own);
        *own = moved;
        theirs = after;
    }
    undo.retain(|own| !own.is_empty());
}

/// On which side of what's inserted right at it a place stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stays {
    /// Someone's cursor, when another types there: their next letter comes where they were.
    Before,
    /// Your own cursor, when you type.
    After,
}

/// The lines of a text, each with its line break.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// More pairs of lines than this aren't compared: then the whole stretch differs.
const MOST_LINE_PAIRS: usize = MAX_DOC_LINES * MAX_DOC_LINES;

/// The most lines `old` and `new` have in common in the same order, by where they are in each.
fn lines_in_both(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    if old.len().saturating_mul(new.len()) > MOST_LINE_PAIRS {
        return Vec::new();
    }
    let wide = new.len() + 1;
    // How many there are from line i of the old and line j of the new on.
    let mut most = vec![0_u16; (old.len() + 1) * wide];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            most[i * wide + j] = match old[i] == new[j] {
                true => most[(i + 1) * wide + j + 1].saturating_add(1),
                false => most[(i + 1) * wide + j].max(most[i * wide + j + 1]),
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut both = Vec::new();
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            both.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if most[(i + 1) * wide + j] >= most[i * wide + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    both
}

/// The characters that are left of a text.
struct Chars<'a>(&'a str);

impl<'a> Chars<'a> {
    fn of(text: &'a str) -> Chars<'a> {
        Chars(text)
    }

    /// The next `n`; nothing is taken if there are fewer.
    fn take(&mut self, n: usize) -> Option<&'a str> {
        let end = match self.0.char_indices().nth(n) {
            Some((i, _)) => i,
            None if self.0.chars().count() == n => self.0.len(),
            None => return None,
        };
        let (taken, rest) = self.0.split_at(end);
        self.0 = rest;
        Some(taken)
    }
}

/// An edit as a walk over the text it was made on.
#[derive(Debug, Clone, Copy)]
enum Step<'a> {
    Keep(usize),
    Put(&'a str),
    Drop(usize),
    /// Everything that's left is kept.
    Rest,
}

impl Step<'_> {
    /// How much of the text it walks over; `None` for all that's left.
    fn len(&self) -> Option<usize> {
        match self {
            Step::Keep(n) | Step::Drop(n) => Some(*n),
            Step::Put(_) => Some(0),
            Step::Rest => None,
        }
    }
}

/// How far two steps go together. Never asked for two [`Step::Rest`].
fn shorter(a: Step, b: Step) -> usize {
    match (a.len(), b.len()) {
        (Some(a), Some(b)) => a.min(b),
        (Some(n), None) | (None, Some(n)) => n,
        (None, None) => 0,
    }
}

/// The steps of an edit. Within a part, what's put comes before what's dropped.
struct Steps<'a> {
    parts: &'a [DocEditPart],
    /// Of the first of `parts`: what's still to put, and to drop.
    put: &'a str,
    drop: usize,
    /// Where in the text the walk is.
    at: usize,
}

impl<'a> Steps<'a> {
    fn of(edit: &'a DocEdit) -> Steps<'a> {
        let mut steps = Steps {
            parts: &edit.0,
            put: "",
            drop: 0,
            at: 0,
        };
        steps.look_at_part();
        steps
    }

    fn look_at_part(&mut self) {
        if let Some(part) = self.parts.first() {
            self.put = &part.text;
            self.drop = part.removed;
        }
    }

    fn next(&self) -> Step<'a> {
        match self.parts.first() {
            None => Step::Rest,
            Some(part) if part.at > self.at => Step::Keep(part.at - self.at),
            Some(_) if !self.put.is_empty() => Step::Put(self.put),
            Some(_) => Step::Drop(self.drop),
        }
    }

    /// Go over `n` characters of what [`Self::next`] keeps or drops.
    fn pass(&mut self, n: usize) {
        if let Step::Drop(_) = self.next() {
            self.drop = self.drop.saturating_sub(n);
        }
        self.at += n;
        self.leave_done_part();
    }

    /// Go past all that [`Self::next`] puts.
    fn pass_put(&mut self) {
        self.put = "";
        self.leave_done_part();
    }

    fn pass_some_put(&mut self, n: usize) {
        let mut rest = Chars::of(self.put);
        self.put = match rest.take(n) {
            Some(_) => rest.0,
            None => "",
        };
        self.leave_done_part();
    }

    fn leave_done_part(&mut self) {
        let started = self.parts.first().is_some_and(|p| p.at <= self.at);
        if started && self.put.is_empty() && self.drop == 0 {
            self.parts = self.parts.get(1..).unwrap_or_default();
            self.look_at_part();
        }
    }
}

/// An edit being made from the start of the text on, always in its one form.
#[derive(Default)]
struct Building {
    parts: Vec<DocEditPart>,
    /// Where in the text it is.
    at: usize,
}

impl Building {
    fn keep(&mut self, n: usize) {
        self.at += n;
    }

    /// The part that ends here, or a new one.
    fn part(&mut self) -> &mut DocEditPart {
        let at = self.at;
        if self.parts.last().is_none_or(|last| last.end() != at) {
            self.parts.push(DocEditPart {
                at,
                removed: 0,
                text: String::new(),
            });
        }
        let last = self.parts.len() - 1;
        &mut self.parts[last]
    }

    fn put(&mut self, text: &str) {
        if !text.is_empty() {
            self.part().text.push_str(text);
        }
    }

    fn drop(&mut self, n: usize) {
        if n > 0 {
            self.part().removed += n;
            self.at += n;
        }
    }

    /// `old`, which is what comes next, becomes `new`.
    fn change(&mut self, old: &str, new: &str) {
        let mut at = 0;
        for part in DocEdit::spanning(old, new).0 {
            self.keep(part.at - at);
            self.put(&part.text);
            self.drop(part.removed);
            at = part.end();
        }
        self.keep(old.chars().count() - at);
    }

    fn done(self) -> DocEdit {
        DocEdit(self.parts)
    }
}

#[cfg(test)]
#[path = "doc_edit_tests.rs"]
mod tests;
