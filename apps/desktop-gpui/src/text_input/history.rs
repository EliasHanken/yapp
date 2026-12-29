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
//! Each step is kept as the edit that takes it back ([`DocEdit`]), not as a copy of the text.
//! So in a page that several people write, it's moved past what others wrote since
//! ([`History::others_wrote`]), and undo takes back only one's own.
//!
//! Places are counted in characters (`char`s), as in an edit.

use std::collections::VecDeque;
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;
use yapp_domain::{DocEdit, Stays};

/// The most steps kept, and the most text in them (bytes): the oldest go first.
const MOST_STEPS: usize = 500;
const MOST_TEXT: usize = 2 * 1024 * 1024;

/// One replacement: at the character `at`, `removed` went and `added` came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub at: usize,
    pub removed: String,
    pub added: String,
}

impl Change {
    /// The edit that takes it back.
    fn back(&self) -> DocEdit {
        DocEdit::replacing(self.at, self.added.chars().count(), self.removed.as_str())
    }
}

/// What was selected, and whether the caret is at its start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selected {
    pub range: Range<usize>,
    pub reversed: bool,
}

impl Selected {
    /// The same words after someone else's `edit`.
    pub fn moved(&self, edit: &DocEdit) -> Selected {
        Selected {
            range: edit.stretch(self.range.clone()),
            reversed: self.reversed,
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

/// One undo, or one redo.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    /// What does it, on the text that the steps after it leave once they're done.
    edit: DocEdit,
    /// What was selected before it was done the first time, and after.
    before: Selected,
    after: Selected,
}

impl Step {
    fn text(&self) -> usize {
        self.edit.parts().iter().map(|p| p.text.len()).sum()
    }
}

/// Whether what's typed next may belong to the last step, and as what.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Open {
    #[default]
    No,
    /// Letters up to `end`; `spaced` after a space, when the next word is another step.
    Typing {
        end: usize,
        spaced: bool,
    },
    /// ⌫ or ⌦, at this place.
    Deleting {
        at: usize,
    },
    Composing,
}

/// [`History::undo`] or [`History::redo`].
pub(crate) type Through =
    fn(&mut History, &mut dyn FnMut(&DocEdit) -> Option<DocEdit>) -> Option<Selected>;

/// What can be undone in one text, and redone.
#[derive(Debug, Default)]
pub(crate) struct History {
    done: VecDeque<Step>,
    undone: Vec<Step>,
    open: Open,
    /// What was open when the input method began.
    was_open: Open,
    /// The text kept in `done`, in bytes.
    text: usize,
}

impl History {
    /// `change` was made: what was selected `before` it, and is `after`.
    pub fn record(&mut self, change: &Change, before: Selected, after: Selected, how: How) {
        if self.open == Open::Composing {
            self.join(change, after);
            if how != How::Composing {
                self.compose_ends(&change.added);
            }
            return;
        }
        if change.removed == change.added && how != How::Composing {
            return;
        }
        self.undone.clear();
        let open = match how {
            How::Keys => opens(change),
            How::AtOnce => Open::No,
            How::Composing => Open::Composing,
        };
        if how == How::Keys && self.goes_on(change) {
            self.join(change, after);
        } else {
            self.push(change.back(), before, after);
        }
        if open == Open::Composing {
            self.was_open = self.open;
        }
        self.open = open;
    }

    /// Something was changed in several places at once: `back` takes it all back, in one step.
    pub fn record_edit(&mut self, back: DocEdit, before: Selected, after: Selected) {
        if !back.is_empty() {
            self.undone.clear();
            self.open = Open::No;
            self.push(back, before, after);
        }
    }

    /// The input method is done, and `left` is there: that's a step, or part of the word it's
    /// in.
    pub fn compose_ends(&mut self, left: &str) {
        if self.open != Open::Composing {
            return;
        }
        self.open = Open::No;
        let Some(step) = self.done.pop_back() else {
            return;
        };
        self.text -= step.text();
        let long = left.chars().count();
        match step.edit.parts() {
            [] => {}
            // One letter is as good as typed.
            [part] if part.removed == long && one_character(left) => {
                let change = Change {
                    at: part.at,
                    removed: part.text.clone(),
                    added: left.to_owned(),
                };
                self.open = self.was_open;
                self.record(&change, step.before, step.after, How::Keys);
            }
            // It gave up, and what's there is what was.
            [part] if part.removed == long && part.text == left => {}
            _ => self.push(step.edit, step.before, step.after),
        }
    }

    fn push(&mut self, edit: DocEdit, before: Selected, after: Selected) {
        let step = Step {
            edit,
            before,
            after,
        };
        self.text += step.text();
        self.done.push_back(step);
        // Never the last one: what was just done can always be undone.
        while self.done.len() > 1 && (self.done.len() > MOST_STEPS || self.text > MOST_TEXT) {
            if let Some(oldest) = self.done.pop_front() {
                self.text -= oldest.text();
            }
        }
    }

    /// Whether `change`, made by a key, belongs to the last step.
    fn goes_on(&self, change: &Change) -> bool {
        match (self.open, opens(change)) {
            (Open::Typing { end, spaced }, Open::Typing { spaced: space, .. }) => {
                let same_word = space || !spaced;
                same_word && change.added != "\n" && change.removed.is_empty() && change.at == end
            }
            // ⌫ ends where the last one began, ⌦ begins there.
            (Open::Deleting { at }, Open::Deleting { .. }) => {
                change.at == at || change.at + change.removed.chars().count() == at
            }
            _ => false,
        }
    }

    /// Add `change` to the last step.
    fn join(&mut self, change: &Change, after: Selected) {
        if let Some(step) = self.done.back_mut() {
            self.text -= step.text();
            step.edit = change.back().then(&step.edit);
            step.after = after;
            self.text += step.text();
        }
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

    /// Someone else's edit is in the text: what can be undone and redone is moved past it.
    pub fn others_wrote(&mut self, theirs: &DocEdit) {
        match &mut self.open {
            Open::Typing { end: at, .. } | Open::Deleting { at } => {
                *at = theirs.place(*at, Stays::Before);
            }
            Open::No | Open::Composing => {}
        }
        // From the one that's on the text of now to the oldest, each on the text that the one
        // after it leaves.
        let mut now = theirs.clone();
        for step in self.done.iter_mut().rev() {
            step.after = step.after.moved(&now);
            now = move_past(&mut step.edit, &now);
            step.before = match step.before.range.is_empty() {
                // Where the caret is when it's taken back: right there, not before what
                // someone else wrote at the same place.
                true => {
                    let at = step.edit.place(step.after.range.end, Stays::After);
                    Selected {
                        range: at..at,
                        reversed: false,
                    }
                }
                false => step.before.moved(&now),
            };
        }
        let mut now = theirs.clone();
        for step in self.undone.iter_mut().rev() {
            step.before = step.before.moved(&now);
            now = move_past(&mut step.edit, &now);
            step.after = step.after.moved(&now);
        }
        // What an input method is at stays, also when nothing is left of it.
        let composing = self.open == Open::Composing;
        let last = self.done.len().saturating_sub(1);
        let mut ix = 0;
        self.done.retain(|step| {
            ix += 1;
            !step.edit.is_empty() || composing && ix - 1 == last
        });
        self.undone.retain(|step| !step.edit.is_empty());
        self.text = self.done.iter().map(Step::text).sum();
    }

    /// What [`Self::undo`] would do to the text.
    pub fn next_undo(&self) -> Option<&DocEdit> {
        let last = self.done.back().filter(|_| self.can_undo());
        last.map(|step| &step.edit)
    }

    /// What [`Self::redo`] would.
    pub fn next_redo(&self) -> Option<&DocEdit> {
        let last = self.undone.last().filter(|_| self.can_redo());
        last.map(|step| &step.edit)
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty() && self.open != Open::Composing
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty() && self.open != Open::Composing
    }

    /// Take back the last step: `make` puts the edit in the text, and gives the one that takes
    /// that back. What's selected then; `None` if there's nothing to undo.
    pub fn undo(&mut self, make: &mut dyn FnMut(&DocEdit) -> Option<DocEdit>) -> Option<Selected> {
        if !self.can_undo() {
            return None;
        }
        let mut step = self.done.pop_back()?;
        self.text -= step.text();
        self.open = Open::No;
        step.edit = self.made(make(&step.edit))?;
        let selected = step.before.clone();
        self.undone.push(step);
        Some(selected)
    }

    /// Do the step undone last again.
    pub fn redo(&mut self, make: &mut dyn FnMut(&DocEdit) -> Option<DocEdit>) -> Option<Selected> {
        if !self.can_redo() {
            return None;
        }
        let step = self.undone.pop()?;
        self.open = Open::No;
        let edit = self.made(make(&step.edit))?;
        self.push(edit, step.before, step.after.clone());
        Some(step.after)
    }

    /// An edit that doesn't fit the text isn't one of this text, and neither is the rest.
    fn made(&mut self, back: Option<DocEdit>) -> Option<DocEdit> {
        if back.is_none() {
            log::error!("the text isn't the one its undo is of: undo is forgotten");
            self.forget();
        }
        back
    }
}

/// Move `own` past `theirs`, which was made on the same text; and `theirs` past `own`.
fn move_past(own: &mut DocEdit, theirs: &DocEdit) -> DocEdit {
    let (theirs, moved) = DocEdit::past_each_other(theirs, own);
    *own = moved;
    theirs
}

/// What a `change` made by a key leaves open.
fn opens(change: &Change) -> Open {
    match (change.removed.as_str(), change.added.as_str()) {
        (removed, "") if one_character(removed) => Open::Deleting { at: change.at },
        (_, added) if one_character(added) => Open::Typing {
            end: change.at + added.chars().count(),
            // A line break is at the start of its step, the word after it in it.
            spaced: added != "\n" && added.chars().all(char::is_whitespace),
        },
        _ => Open::No,
    }
}

/// Whether `text` is one character as people see them.
fn one_character(text: &str) -> bool {
    text.graphemes(true).take(2).count() == 1
}

#[cfg(test)]
mod tests;
