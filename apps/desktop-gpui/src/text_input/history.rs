//! Undo and redo: what was done to a field's text, in steps as people think of them.
//!
//! - A word typed is one step, with the spaces after it. A line break begins another.
//! - Deleting letter by letter, one way, is one step however long the key is held.
//! - What comes at once is a step of its own: a paste, a cut, formatting, a suggestion, a
//!   phrase from an input method (IME). What an input method shows on the way isn't kept. A
//!   letter with a dead key (´ then e) comes this way too, and belongs to its word.
//! - Moving the caret ends a step, so what's typed elsewhere is another.
//!
//! No clock: how fast someone types changes nothing.
//!
//! Each step is kept as the replacements that made it, not as a copy of the text. So a page
//! that several people write (docs/plans/2026-12-27-docs.md, slice 13) can move a step past
//! what others wrote since, and undo only one's own.

use std::collections::VecDeque;
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

/// The most steps kept, and the most text in them (bytes): the oldest go first.
const MOST_STEPS: usize = 500;
const MOST_TEXT: usize = 2 * 1024 * 1024;

/// One replacement: at the byte offset `at`, `removed` went and `added` came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub at: usize,
    pub removed: String,
    pub added: String,
}

impl Change {
    /// What was replaced, in the text before.
    pub fn before(&self) -> Range<usize> {
        self.at..self.at + self.removed.len()
    }

    /// What it was replaced with, in the text after.
    pub fn after(&self) -> Range<usize> {
        self.at..self.at + self.added.len()
    }

    /// The change that takes this one back.
    pub fn back(&self) -> Change {
        Change {
            at: self.at,
            removed: self.added.clone(),
            added: self.removed.clone(),
        }
    }

    fn text(&self) -> usize {
        self.removed.len() + self.added.len()
    }

    /// This and then `next` as one replacement, if `next` touches what this one put in.
    fn then(&self, next: &Change) -> Option<Change> {
        let (mine, theirs) = (self.after(), next.before());
        if theirs.start > mine.end || theirs.end < mine.start {
            return None;
        }
        // Of what `next` took: before mine, mine, and after mine.
        let before = mine.start.saturating_sub(theirs.start);
        let after = theirs.end.saturating_sub(mine.end);
        let removed = [
            next.removed.get(..before)?,
            &self.removed,
            next.removed.get(next.removed.len() - after..)?,
        ];
        let kept_before = self.added.get(..theirs.start.saturating_sub(mine.start))?;
        let kept_after = match theirs.end < mine.end {
            true => self.added.get(theirs.end - mine.start..)?,
            false => "",
        };
        Some(Change {
            at: mine.start.min(theirs.start),
            removed: removed.concat(),
            added: [kept_before, &next.added, kept_after].concat(),
        })
    }
}

/// What was selected, and whether the caret is at its start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selected {
    pub range: Range<usize>,
    pub reversed: bool,
}

#[cfg(test)]
impl Selected {
    pub fn caret(at: usize) -> Selected {
        Selected {
            range: at..at,
            reversed: false,
        }
    }
}

/// How a change came about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum How {
    /// By a key: it may go on with the step before.
    Keys,
    /// All at once.
    AtOnce,
    /// By an input method that isn't done yet: one step with what comes until it is.
    Composing,
}

/// One undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    /// In the order they were made.
    pub changes: Vec<Change>,
    pub before: Selected,
    pub after: Selected,
}

/// Whether what's typed next may belong to the last step, and as what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    No,
    /// Letters; `true` after a space, when the next word is another step.
    Typing(bool),
    /// ⌫ or ⌦.
    Deleting,
    Composing,
}

/// What can be undone in one text, and redone.
#[derive(Debug)]
pub(crate) struct History {
    done: VecDeque<Step>,
    undone: Vec<Step>,
    open: Open,
    /// What was open when the input method began.
    was_open: Open,
    /// The text kept in `done`, in bytes.
    text: usize,
}

impl Default for History {
    fn default() -> Self {
        History {
            done: VecDeque::new(),
            undone: Vec::new(),
            open: Open::No,
            was_open: Open::No,
            text: 0,
        }
    }
}

impl History {
    /// `change` was made: what was selected `before` it, and is `after`.
    pub fn record(&mut self, change: Change, before: Selected, after: Selected, how: How) {
        if self.open == Open::Composing {
            return self.composed(change, after, how);
        }
        if change.removed == change.added && how != How::Composing {
            return;
        }
        self.undone.clear();
        let open = match how {
            How::Keys => opens(&change),
            How::AtOnce => Open::No,
            How::Composing => Open::Composing,
        };
        if how != How::Composing && self.goes_on(&change, open) {
            self.join(change, after);
        } else {
            self.text += change.text();
            self.done.push_back(Step {
                changes: vec![change],
                before,
                after,
            });
        }
        if open == Open::Composing {
            self.was_open = self.open;
        }
        self.open = open;
        self.forget_the_oldest();
    }

    /// The input method's next `change`, in the step it has begun.
    fn composed(&mut self, change: Change, after: Selected, how: How) {
        self.join(change, after);
        if how != How::Composing {
            self.compose_ends();
        }
    }

    /// The input method is done: what it left is a step, or part of the word it's in.
    pub fn compose_ends(&mut self) {
        if self.open != Open::Composing {
            return;
        }
        self.open = Open::No;
        let Some(step) = self.done.pop_back() else {
            return;
        };
        self.text -= step.text();
        let nothing = step.changes.iter().all(|c| c.removed == c.added);
        if nothing {
            return;
        }
        match <[Change; 1]>::try_from(step.changes) {
            // One letter is as good as typed.
            Ok([change]) if one_character(&change.added) => {
                self.open = self.was_open;
                self.record(change, step.before, step.after, How::Keys);
            }
            Ok([change]) => self.push(vec![change], step.before, step.after),
            Err(changes) => self.push(changes, step.before, step.after),
        }
    }

    fn push(&mut self, changes: Vec<Change>, before: Selected, after: Selected) {
        let step = Step {
            changes,
            before,
            after,
        };
        self.text += step.text();
        self.done.push_back(step);
        self.forget_the_oldest();
    }

    /// Whether `change`, which would leave the step `open`, belongs to the last one.
    fn goes_on(&self, change: &Change, open: Open) -> bool {
        let Some(last) = self.done.back().and_then(|s| s.changes.last()) else {
            return false;
        };
        match (self.open, open) {
            (Open::Typing(spaced), Open::Typing(space)) => {
                let same_word = space || !spaced;
                same_word
                    && change.added != "\n"
                    && change.removed.is_empty()
                    && change.at == last.after().end
            }
            // ⌫ ends where the last one began, ⌦ begins there.
            (Open::Deleting, Open::Deleting) => {
                change.before().end == last.at || change.at == last.at
            }
            _ => false,
        }
    }

    /// Add `change` to the last step, as one replacement where they touch.
    fn join(&mut self, change: Change, after: Selected) {
        let Some(step) = self.done.back_mut() else {
            return;
        };
        self.text -= step.text();
        let joined = step.changes.last().and_then(|last| last.then(&change));
        match (joined, step.changes.last_mut()) {
            (Some(joined), Some(last)) => *last = joined,
            _ => step.changes.push(change),
        }
        step.after = after;
        self.text += step.text();
    }

    /// The caret went elsewhere: what's typed next is another step.
    pub fn close(&mut self) {
        if self.open != Open::Composing {
            self.open = Open::No;
        }
    }

    /// The text is another one now: nothing of this can be undone in it.
    pub fn forget(&mut self) {
        *self = History::default();
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty() && self.open != Open::Composing
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty() && self.open != Open::Composing
    }

    /// The last step, to take back: its changes from the last to the first, each
    /// [`Change::back`]. It can be redone after.
    pub fn undo(&mut self) -> Option<Step> {
        if !self.can_undo() {
            return None;
        }
        let step = self.done.pop_back()?;
        self.text -= step.text();
        self.open = Open::No;
        self.undone.push(step.clone());
        Some(step)
    }

    /// The step undone last, to make again.
    pub fn redo(&mut self) -> Option<Step> {
        if !self.can_redo() {
            return None;
        }
        let step = self.undone.pop()?;
        self.text += step.text();
        self.open = Open::No;
        self.done.push_back(step.clone());
        Some(step)
    }

    /// Never the last one: what was just done can always be undone.
    fn forget_the_oldest(&mut self) {
        while self.done.len() > 1 && (self.done.len() > MOST_STEPS || self.text > MOST_TEXT) {
            if let Some(step) = self.done.pop_front() {
                self.text -= step.text();
            }
        }
    }
}

impl Step {
    fn text(&self) -> usize {
        self.changes.iter().map(Change::text).sum()
    }
}

/// What a `change` made by a key leaves open.
fn opens(change: &Change) -> Open {
    match (change.removed.as_str(), change.added.as_str()) {
        (removed, "") if one_character(removed) => Open::Deleting,
        (_, added) if one_character(added) => {
            // A line break is at the start of its step, the word after it in it.
            Open::Typing(added != "\n" && added.chars().all(char::is_whitespace))
        }
        _ => Open::No,
    }
}

/// Whether `text` is one character as people see them.
fn one_character(text: &str) -> bool {
    text.graphemes(true).take(2).count() == 1
}

#[cfg(test)]
mod tests;
