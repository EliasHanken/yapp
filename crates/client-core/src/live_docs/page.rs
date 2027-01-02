//! A page as this device has it: what the server has, and on top of it what was written here and
//! isn't in it yet. Nothing in here waits or asks: [`super`] does.
//!
//! ```text
//! theirs --sent--> --waiting--> text --(untaken by a view)--> what that view shows
//! ```
//!
//! An edit from the server goes under `sent` and `waiting`, which move past it with the same rule
//! the server uses ([`DocEdit::past_each_other`]). So everyone ends with the same text.

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use yapp_domain::{DocEdit, DocEditError, DocEditId, DocEditPart, Stays};
use yapp_protocol::docs_comments::{DocCommentsResponse, DocThreadDto, DocWords};
use yapp_protocol::docs_live::{DocCursorDto, DocCursors, DocEditedDto, DocSelection};

/// So many of the newest edits are held, to move cursors past that were told before them.
const RECENT: usize = 200;

/// An own edit that was sent, or is about to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Sent {
    pub(super) id: DocEditId,
    #[serde(deserialize_with = "kept_edit")]
    pub(super) edit: DocEdit,
}

/// What's kept on this device of a page with something in it that the server hasn't.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Unsent {
    number: u64,
    theirs: String,
    sent: Option<Sent>,
    /// One after the other.
    #[serde(deserialize_with = "kept_edits")]
    waiting: Vec<DocEdit>,
}

/// An edit as it was kept. It may be over the limits for what's sent: others can have made the
/// page longer than a page may be, with what's written here on top.
fn as_kept(parts: Vec<DocEditPart>) -> Result<DocEdit, &'static str> {
    if let Ok(edit) = DocEdit::try_from(parts.clone()) {
        return Ok(edit);
    }
    let end = |part: &DocEditPart| part.at.checked_add(part.removed);
    let in_order = parts.is_sorted_by(|a, b| end(a).is_some_and(|end| end <= b.at));
    if !in_order || parts.last().is_some_and(|last| end(last).is_none()) {
        return Err("the parts of a kept edit aren't in order");
    }
    // From the end of the text, so that none moves what's still to come.
    let parts = parts.into_iter().rev();
    let edits = parts.map(|part| DocEdit::replacing(part.at, part.removed, part.text));
    Ok(joined(edits))
}

fn kept_edit<'de, D: Deserializer<'de>>(from: D) -> Result<DocEdit, D::Error> {
    as_kept(Vec::deserialize(from)?).map_err(D::Error::custom)
}

fn kept_edits<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<DocEdit>, D::Error> {
    let edits = Vec::<Vec<DocEditPart>>::deserialize(from)?;
    let edits = edits.into_iter().map(as_kept);
    edits.collect::<Result<_, _>>().map_err(D::Error::custom)
}

/// What can still be read of an [`Unsent`] that can't be read as one: the page as it was, and
/// what was written in it after that.
pub(super) fn words_of(unsent: &str) -> String {
    let words = || {
        let kept: Value = serde_json::from_str(unsent).ok()?;
        let mut words = kept["theirs"].as_str()?.to_owned();
        let sent = std::iter::once(&kept["sent"]["edit"]);
        let edits = sent.chain(kept["waiting"].as_array().into_iter().flatten());
        for part in edits.filter_map(Value::as_array).flatten() {
            if let Some(added) = part["text"].as_str() {
                words.push('\n');
                words.push_str(added);
            }
        }
        Some(words)
    };
    words().unwrap_or_else(|| unsent.to_owned())
}

fn joined(pieces: impl IntoIterator<Item = DocEdit>) -> DocEdit {
    let pieces = pieces.into_iter();
    pieces.fold(DocEdit::default(), |all, next| all.then(&next))
}

/// Some words after `edit`: `None` once they're gone.
fn words_after(at: DocSelection, edit: &DocEdit) -> Option<DocSelection> {
    let at = at.moved_past(edit, Stays::Before);
    (at.from < at.to).then_some(at)
}

/// The server's edits don't fit what's here: it has to be read anew.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DoesntFit;

#[derive(Debug, Default)]
pub(super) struct Page {
    /// The newest edit in `theirs`.
    number: u64,
    theirs: String,
    sent: Option<Sent>,
    waiting: DocEdit,
    text: String,
    /// What each view hasn't taken yet.
    views: HashMap<u64, DocEdit>,
    /// Edits that came before one in front of them.
    early: BTreeMap<u64, DocEditedDto>,
    /// How far the server said its edits go.
    known: u64,
    recent: VecDeque<(u64, DocEdit)>,
    /// This device, among the cursors: the server tells everyone of all of them.
    you: Option<u32>,
    /// Everyone's cursors, in `theirs`.
    cursors: BTreeMap<u32, DocCursorDto>,
    /// Told of a text that isn't here yet.
    later: Vec<DocCursors>,
    /// Your own cursor in `text`, and whether the server has it.
    own_cursor: Option<DocSelection>,
    cursor_told: bool,
    /// How often the text was another one at once.
    anew: u64,
    /// What's said about the page, its places in `theirs`.
    threads: Vec<DocThreadDto>,
    /// That was heard, and isn't of a page read anew since.
    knows_threads: bool,
    /// Words somebody chose to write about, in `text`.
    marks: HashMap<u64, Option<DocSelection>>,
}

impl Unsent {
    /// Of the edit that was sent, or is about to be.
    pub(super) fn sent_id(&self) -> Option<DocEditId> {
        self.sent.as_ref().map(|sent| sent.id)
    }
}

impl Page {
    /// As it was kept. `None` if it doesn't fit together.
    pub(super) fn kept(unsent: Unsent) -> Option<Page> {
        let mut page = Page {
            number: unsent.number,
            theirs: unsent.theirs,
            sent: unsent.sent,
            waiting: joined(unsent.waiting),
            ..Page::default()
        };
        page.text = page.own().apply(&page.theirs).ok()?;
        Some(page)
    }

    /// To be kept: `None` if the server has everything.
    pub(super) fn unsent(&self) -> Option<Unsent> {
        self.has_unsent().then(|| Unsent {
            number: self.number,
            theirs: self.theirs.clone(),
            sent: self.sent.clone(),
            waiting: self.waiting.clone().in_sendable_pieces(),
        })
    }

    pub(super) fn anew(&self) -> u64 {
        self.anew
    }

    pub(super) fn has_unsent(&self) -> bool {
        self.sent.is_some() || !self.waiting.is_empty()
    }

    pub(super) fn number(&self) -> u64 {
        self.number
    }

    /// The text as the server has it.
    pub(super) fn theirs(&self) -> &str {
        &self.theirs
    }

    #[cfg(test)]
    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// Everything of your own that the server doesn't have, as one.
    fn own(&self) -> DocEdit {
        match &self.sent {
            Some(sent) => sent.edit.then(&self.waiting),
            None => self.waiting.clone(),
        }
    }

    /// `view` shows the text as it is now.
    pub(super) fn show(&mut self, view: u64) -> String {
        self.views.insert(view, DocEdit::default());
        self.text.clone()
    }

    /// `view` has nothing yet.
    pub(super) fn add_view(&mut self, view: u64) {
        let all = DocEdit::replacing(0, 0, self.text.as_str());
        self.views.insert(view, all);
    }

    /// Whoever looks at `other` looks at this one, and has nothing of it yet.
    pub(super) fn takes_views_of(&mut self, other: &Page) {
        for view in other.views.keys() {
            self.add_view(*view);
        }
    }

    pub(super) fn drop_view(&mut self, view: u64) {
        self.views.remove(&view);
    }

    pub(super) fn has_views(&self) -> bool {
        !self.views.is_empty()
    }

    /// What `view` has to put into the text it shows.
    pub(super) fn take(&mut self, view: u64) -> DocEdit {
        self.views
            .get_mut(&view)
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Somebody wrote `edit` in the text `view` shows.
    pub(super) fn write(&mut self, view: u64, edit: &DocEdit) -> Result<(), DocEditError> {
        let untaken = self.views.get(&view).cloned().unwrap_or_default();
        let (untaken, own) = DocEdit::past_each_other(&untaken, edit);
        self.text = own.apply_to_doc(&self.text)?;
        self.waiting = self.waiting.then(&own);
        for (other, theirs) in &mut self.views {
            if *other != view {
                *theirs = theirs.then(&own);
            }
        }
        self.views.insert(view, untaken);
        self.own_cursor = self.own_cursor.map(|at| at.moved_past(&own, Stays::After));
        self.move_marks(&own);
        Ok(())
    }

    /// Your cursor is at `at` in the text `view` shows.
    pub(super) fn point(&mut self, view: u64, at: DocSelection) {
        let at = match self.views.get(&view) {
            Some(untaken) => at.moved_past(untaken, Stays::Before),
            None => at,
        };
        if self.own_cursor != Some(at) {
            self.own_cursor = Some(at);
            self.cursor_told = false;
        }
    }

    /// The next edit to send, or the last one again: made on [`Self::number`]. With your cursor,
    /// if nothing is written after it.
    pub(super) fn next_to_send(&mut self) -> Option<(Sent, Option<DocSelection>)> {
        if self.sent.is_none() && !self.waiting.is_empty() {
            let mut pieces = std::mem::take(&mut self.waiting)
                .in_sendable_pieces()
                .into_iter();
            self.sent = pieces.next().map(|edit| Sent {
                id: DocEditId::new(),
                edit,
            });
            self.waiting = joined(pieces);
        }
        let sent = self.sent.clone()?;
        let cursor = self.own_cursor.filter(|_| self.waiting.is_empty());
        self.cursor_told |= cursor.is_some();
        Some((sent, cursor))
    }

    /// Your cursor, if the server hasn't heard where it is: in the text after [`Self::number`].
    /// While something waits to be sent it goes along with that.
    pub(super) fn cursor_to_tell(&self) -> Option<DocSelection> {
        (self.own_cursor).filter(|_| !self.cursor_told && !self.has_unsent())
    }

    pub(super) fn told_cursor(&mut self) {
        self.cursor_told = true;
    }

    /// The server has forgotten where you are.
    pub(super) fn cursor_is_forgotten(&mut self) {
        self.cursor_told = false;
    }

    /// The server has edits up to `number`.
    pub(super) fn goes_to(&mut self, number: u64) {
        self.known = self.known.max(number);
    }

    /// The server is asked for the page anew. What it told before that is in its answer; if it was
    /// set back since, it never comes again.
    pub(super) fn forget_told(&mut self) {
        self.early.clear();
        self.known = 0;
    }

    /// How far the server said its edits go.
    pub(super) fn known(&self) -> u64 {
        self.known
    }

    /// The server gave all it has, asked once it had said that its edits go to `known`. If they
    /// don't, nothing is missing.
    pub(super) fn has_all(&mut self, known: u64) {
        if self.known == known {
            self.known = self.number;
        }
    }

    /// Some of the server's edits are missing here.
    pub(super) fn is_behind(&self) -> bool {
        self.known > self.number
    }

    /// The server has `edits`, in any order and maybe some of them known.
    pub(super) fn hear(&mut self, edits: Vec<DocEditedDto>) -> Result<(), DoesntFit> {
        for edit in edits {
            self.goes_to(edit.number);
            if edit.number > self.number {
                self.early.insert(edit.number, edit);
            }
        }
        self.catch_up()
    }

    fn catch_up(&mut self) -> Result<(), DoesntFit> {
        while let Some(edit) = self.early.remove(&(self.number + 1)) {
            self.put_in(edit)?;
        }
        for told in std::mem::take(&mut self.later) {
            self.hear_cursors(told);
        }
        Ok(())
    }

    fn put_in(&mut self, new: DocEditedDto) -> Result<(), DoesntFit> {
        self.theirs = new.edit.apply(&self.theirs).map_err(|_| DoesntFit)?;
        self.number = new.number;
        for cursor in self.cursors.values_mut() {
            cursor.at = cursor.at.moved_past(&new.edit, Stays::Before);
        }
        for thread in &mut self.threads {
            thread.at = thread.at.and_then(|at| words_after(at, &new.edit));
        }
        let shown = match self.sent.take_if(|sent| sent.id == new.id) {
            // Your own, which is in the text already.
            Some(sent) if sent.edit == new.edit => DocEdit::default(),
            Some(_) => {
                // The server moved it otherwise. What you see stays as it is.
                self.waiting = DocEdit::between(&self.theirs, &self.text);
                DocEdit::default()
            }
            None => {
                let mut theirs = new.edit.clone();
                if let Some(sent) = &mut self.sent {
                    (theirs, sent.edit) = DocEdit::past_each_other(&theirs, &sent.edit);
                }
                let (theirs, waiting) = DocEdit::past_each_other(&theirs, &self.waiting);
                self.waiting = waiting;
                theirs
            }
        };
        self.text = shown.apply(&self.text).map_err(|_| DoesntFit)?;
        self.shown(&shown);
        self.recent.push_back((new.number, new.edit));
        if self.recent.len() > RECENT {
            self.recent.pop_front();
        }
        Ok(())
    }

    /// `edit` was put into `text`, for the views to take.
    fn shown(&mut self, edit: &DocEdit) {
        for untaken in self.views.values_mut() {
            *untaken = untaken.then(edit);
        }
        self.own_cursor = self.own_cursor.map(|at| at.moved_past(edit, Stays::Before));
        self.move_marks(edit);
    }

    fn move_marks(&mut self, edit: &DocEdit) {
        for mark in self.marks.values_mut() {
            *mark = mark.and_then(|at| words_after(at, edit));
        }
    }

    /// Hold on to the words `at` in the text `view` shows, as `mark`.
    pub(super) fn mark(&mut self, mark: u64, view: u64, at: DocSelection) {
        let at = DocSelection {
            from: at.from.min(at.to),
            to: at.from.max(at.to),
        };
        let at = match self.views.get(&view) {
            Some(untaken) => words_after(at, untaken),
            None => Some(at),
        };
        self.marks.insert(mark, at.filter(|at| at.from < at.to));
    }

    /// Where the words of `mark` are to the server. `None` if they're gone.
    pub(super) fn marked(&self, mark: u64) -> Option<DocWords> {
        let at = self.marks.get(&mark).copied().flatten()?;
        Some(DocWords {
            on: self.number,
            from: at.from,
            to: at.to,
        })
    }

    pub(super) fn drop_mark(&mut self, mark: u64) {
        self.marks.remove(&mark);
    }

    /// What's said about the page. False if it's of a text this one can't be compared with: then
    /// it's to be asked again.
    pub(super) fn set_threads(&mut self, said: DocCommentsResponse) -> bool {
        self.goes_to(said.number);
        let Some(missed) = self.number.checked_sub(said.number) else {
            return false;
        };
        let missed = usize::try_from(missed).unwrap_or(usize::MAX);
        let Some(skipped) = self.recent.len().checked_sub(missed) else {
            return false;
        };
        (self.threads, self.knows_threads) = (said.threads, true);
        for thread in &mut self.threads {
            for (_, edit) in self.recent.iter().skip(skipped) {
                thread.at = thread.at.and_then(|at| words_after(at, edit));
            }
        }
        true
    }

    pub(super) fn knows_threads(&self) -> bool {
        self.knows_threads
    }

    /// What's said about the page, in the text a view shows once it took what's there for it.
    pub(super) fn threads(&self) -> Vec<DocThreadDto> {
        let own = self.own();
        let mut threads = self.threads.clone();
        for thread in &mut threads {
            thread.at = thread.at.and_then(|at| words_after(at, &own));
        }
        threads
    }

    /// Hold `edits` until the page is there: they came before its text.
    pub(super) fn hold(&mut self, edits: Vec<DocEditedDto>) {
        for edit in edits {
            self.goes_to(edit.number);
            self.early.insert(edit.number, edit);
        }
    }

    /// Nothing is here any more, but for who looks at it. What you wrote and the server doesn't
    /// have is given back, as the whole text you had.
    pub(super) fn forget(&mut self) -> Option<String> {
        let had = self.start_anew(0, String::new());
        self.early.clear();
        self.later.clear();
        self.threads.clear();
        self.knows_threads = false;
        (self.known, self.own_cursor) = (0, None);
        had
    }

    /// It's `text` after the edit `number`, whatever was here. What you wrote and the server
    /// doesn't have is given back, as the whole text you had. Edits held for after it go in with
    /// the next [`Self::hear`].
    pub(super) fn start_anew(&mut self, number: u64, text: String) -> Option<String> {
        let had = std::mem::replace(&mut self.text, text.clone());
        let unsent = self.has_unsent();
        let change = DocEdit::between(&had, &text);
        if !change.is_empty() {
            self.anew += 1;
        }
        self.shown(&change);
        (self.number, self.theirs) = (number, text);
        (self.sent, self.waiting) = (None, DocEdit::default());
        self.goes_to(number);
        self.early = self.early.split_off(&(number + 1));
        self.recent.clear();
        self.cursors.clear();
        unsent.then_some(had)
    }

    /// Let go of what the server doesn't have: given back as the whole text you had.
    pub(super) fn give_up(&mut self) -> Option<String> {
        let cursors = std::mem::take(&mut self.cursors);
        let had = self.start_anew(self.number, self.theirs.clone());
        self.cursors = cursors;
        had
    }

    /// These cursors and no others, in the text after [`Self::number`]. Yours is that of the
    /// device `you`.
    pub(super) fn set_cursors(&mut self, you: u32, cursors: Vec<DocCursorDto>) {
        self.you = Some(you);
        self.cursors = cursors.into_iter().map(|c| (c.device, c)).collect();
        for told in std::mem::take(&mut self.later) {
            self.hear_cursors(told);
        }
    }

    pub(super) fn forget_cursors(&mut self) {
        self.cursors.clear();
        self.later.clear();
    }

    /// Hold `told` until the page is there ([`Self::set_cursors`]).
    pub(super) fn hold_cursors(&mut self, told: DocCursors) {
        self.later.push(told);
    }

    pub(super) fn hear_cursors(&mut self, told: DocCursors) {
        if told.number > self.number {
            self.goes_to(told.number);
            return self.later.push(told);
        }
        for gone in &told.gone {
            self.cursors.remove(gone);
        }
        let missed = usize::try_from(self.number - told.number).unwrap_or(usize::MAX);
        let Some(skipped) = self.recent.len().checked_sub(missed) else {
            return;
        };
        for mut cursor in told.cursors {
            for (_, edit) in self.recent.iter().skip(skipped) {
                cursor.at = cursor.at.moved_past(edit, Stays::Before);
            }
            self.cursors.insert(cursor.device, cursor);
        }
    }

    /// Others' cursors, in the text `view` shows once it took what's there for it.
    pub(super) fn cursors(&self) -> Vec<DocCursorDto> {
        let own = self.own();
        let others = (self.cursors.values()).filter(|cursor| Some(cursor.device) != self.you);
        let shown = others.map(|cursor| DocCursorDto {
            at: cursor.at.moved_past(&own, Stays::Before),
            ..*cursor
        });
        shown.collect()
    }
}
