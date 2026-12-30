//! The page editor: a text of up to 50,000 characters, written in Markdown and drawn close
//! to how it reads (docs/plans/2026-12-27-docs.md, "What the editor lacks").
//!
//! - The text is a list of paragraphs ([`text`]). Each is measured once, and only those in
//!   view are shaped and drawn ([`shape`], [`element`]).
//! - It's as high as its text, in a page that scrolls. So it has the page's [`ScrollHandle`]:
//!   what's read stays where it is when the text over it changes.
//! - What's written comes out as [`Edited`], and [`TextEditor::apply_theirs`] puts in what
//!   someone else wrote: the selection stays on its words, and undo takes back only what was
//!   written here.
//! - Whoever keeps the text can be asked before anything is written ([`TextEditor::kept_by`]):
//!   what isn't taken never was in it.
//! - [`TextEditor::set_others`] has the cursors and selections of others. They move with
//!   every edit until they're told anew.
//! - [`TextEditor::set_noted`] has the words with comments, which move along as well.
//!
//! The keys and the events are those of [`crate::text_input`], with moves by word and page
//! on top.

mod bar;
mod dropping;
mod element;
mod flags;
mod input;
mod lists;
mod marking;
mod moves;
mod named;
mod naming;
mod noted;
mod shape;
#[cfg(test)]
mod tests;
mod text;

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, ClipboardItem, Context, CursorStyle, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, Styled as _, Subscription, Task, Window, div, px,
};
use yapp_client_core::composer::ListKey;
use yapp_domain::{DocEdit, Stays, without_hidden_characters};

pub(crate) use self::flags::PressedOther;
pub(crate) use self::moves::*;
pub(crate) use self::named::PressedName;
pub(crate) use self::noted::{Noted, PressedOn};
use self::shape::{Look, Seen};
use self::text::{Count, PageText, Part, Place};
use super::marks::{self, Markup};
use crate::rich_text::RichColors;
use crate::shell::input_colors;
use crate::text_input::history::{Change, History, How, Selected, Through};
use crate::text_input::{
    Cancel, Changed, Copy, Cut, Enter, Escape, FormatBold, FormatCode, FormatItalic, FormatLink,
    InputColors, Navigate, Newline, Paste, PastedFiles, Redo, SelectAll, SendNow, Submit, Undo,
    a11y, pasted_files,
};
use crate::text_model::{difference, normalize_pasted};
use crate::theme::Theme;

/// The word its key context has beside a text field's, for the keys only a page has.
pub(crate) const PAGE_TEXT: &str = "PageText";

/// Something was written here (typed, pasted, undone, …), as others need it to follow. It
/// was made on the text before it, and comes once for each change, in order.
pub(crate) struct Edited(
    #[allow(dead_code)] // Whoever keeps the text has it before ([`TextEditor::kept_by`]).
    pub  DocEdit,
);

/// What breaks a line in Word and elsewhere, and is hidden to YAPP.
const OTHER_BREAKS: [char; 5] = ['\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];

/// So long after someone moved, their name is at their cursor.
const NAMED_FOR: Duration = Duration::from_secs(5);

/// Whoever keeps the text didn't take what was written here: nothing changed.
pub(crate) struct NotTaken;

/// Hears of each edit right before it's made here, and says whether it takes it.
pub(crate) type Keeper = Rc<dyn Fn(&DocEdit) -> bool>;

/// Someone else's cursor, or what they have selected, in characters from the start.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Other {
    /// Their device, which stays the same while they move.
    pub id: u32,
    pub name: SharedString,
    pub color: Hsla,
    /// Behind their name, which is white.
    pub fill: Hsla,
    /// Where they started, and where their cursor is: the same with nothing selected.
    pub anchor: usize,
    pub cursor: usize,
}

/// What's selected: from where it was started to where the caret is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Selection {
    anchor: Place,
    caret: Place,
}

impl Selection {
    fn range(&self) -> Range<Place> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn is_empty(&self) -> bool {
        self.anchor == self.caret
    }
}

/// A paragraph that stays where it is on screen while the text over it changes.
struct Held {
    /// Its start, in characters from the start of the page.
    at: usize,
    /// How far from the start of the text it was drawn.
    top: Pixels,
    /// Where the page was scrolled to then.
    offset: Pixels,
}

pub(crate) struct TextEditor {
    theme: Theme,
    focus_handle: FocusHandle,
    label: SharedString,
    placeholder: SharedString,
    text: PageText,
    selection: Selection,
    /// At the place where a row wraps, the caret is at the end of the row and not at the
    /// start of the next.
    ends_row: bool,
    /// Where ↑ and ↓ go along, until the caret moves otherwise.
    along: Option<Pixels>,
    /// What an input method is composing.
    marked: Option<Range<Place>>,
    history: History,
    keeper: Option<Keeper>,
    /// A character that joins two others and came without the second: it's hidden until that's
    /// there, so it goes in with it.
    joiner: Option<String>,
    others: Vec<Other>,
    /// Whose names are shown at their cursors: they just moved.
    named: HashMap<u32, Task<()>>,
    /// Whose cursor the pointer is on, which shows their name too.
    pointed: Option<u32>,
    #[cfg(test)]
    flags_at: Vec<gpui::Bounds<gpui::Pixels>>,
    /// Words with comments.
    noted: Vec<Noted>,
    /// Words somebody is about to say something about, in characters. Empty once they're gone.
    held_words: Option<Range<usize>>,
    /// The words the page was opened for, in characters: marked for as long as the caret stays.
    found_words: Option<Range<usize>>,
    /// Who may be named in it, once that's known, and where those who are stand in view.
    nameable: Option<super::nameable::Nameable>,
    names_at: Vec<named::NameAt>,
    /// Where something is to go that isn't here yet, in characters from the start.
    place: Option<usize>,
    /// A list is open at the caret ([`Self::set_list_open`]).
    list_open: bool,
    /// The page it's in.
    scroll: ScrollHandle,
    /// The caret is to be brought into view.
    reveal: bool,
    held: Option<Held>,
    look: Option<Look>,
    width: Pixels,
    seen: Option<Seen>,
    /// The words the mouse went down on, while it's held: a drag goes on from all of them.
    pressed: Option<Range<Place>>,
    drags_on: Option<Task<()>>,
    /// The name the mouse went down on, for a click that may become.
    on_name: Option<PressedName>,
    a11y_runs: a11y::RunIds,
    /// Hears that the keys went elsewhere, from when it's first drawn.
    left: Option<Subscription>,
}

impl EventEmitter<Edited> for TextEditor {}
impl EventEmitter<PressedOn> for TextEditor {}
impl EventEmitter<PressedName> for TextEditor {}
impl EventEmitter<PressedOther> for TextEditor {}
impl EventEmitter<NotTaken> for TextEditor {}
impl EventEmitter<Changed> for TextEditor {}
impl EventEmitter<Submit> for TextEditor {}
impl EventEmitter<Cancel> for TextEditor {}
impl EventEmitter<Navigate> for TextEditor {}
impl EventEmitter<PastedFiles> for TextEditor {}

impl Focusable for TextEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextEditor {
    /// An editor for `text`, in a page that scrolls with `scroll`. `label` is what a screen
    /// reader calls it.
    pub(crate) fn new(
        text: &str,
        label: impl Into<SharedString>,
        placeholder: impl Into<SharedString>,
        scroll: ScrollHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = PageText::new(text);
        // As in every field, the caret is at the end. The page still opens at its start.
        let end = text.end();
        TextEditor {
            theme,
            focus_handle: cx.focus_handle().tab_stop(true),
            label: label.into(),
            placeholder: placeholder.into(),
            text,
            selection: Selection {
                anchor: end,
                caret: end,
            },
            ends_row: false,
            along: None,
            marked: None,
            history: History::default(),
            keeper: None,
            joiner: None,
            others: Vec::new(),
            named: HashMap::new(),
            pointed: None,
            #[cfg(test)]
            flags_at: Vec::new(),
            noted: Vec::new(),
            held_words: None,
            found_words: None,
            nameable: None,
            names_at: Vec::new(),
            place: None,
            list_open: false,
            scroll,
            reveal: false,
            held: None,
            look: None,
            width: px(0.),
            seen: None,
            pressed: None,
            drags_on: None,
            on_name: None,
            a11y_runs: Default::default(),
            left: None,
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Ask `keeper` before each change that's made here. What it doesn't take isn't made
    /// ([`NotTaken`]), so the text here and there never part.
    pub(crate) fn kept_by(&mut self, keeper: Keeper) {
        self.keeper = Some(keeper);
    }

    fn is_taken(&self, edit: &DocEdit) -> bool {
        edit.is_empty() || self.keeper.as_ref().is_none_or(|takes| takes(edit))
    }

    /// The caret at the start, where the page opens.
    pub(crate) fn at_the_start(mut self) -> Self {
        self.selection = Selection::default();
        self
    }

    /// The caret at the end, and in view.
    pub(crate) fn go_to_the_end(&mut self, cx: &mut Context<Self>) {
        self.select(self.text.end(), false, cx);
    }

    /// The whole text. It's put together each time: not for every frame.
    pub(crate) fn text(&self) -> String {
        self.text.whole()
    }

    pub(crate) fn chars(&self) -> usize {
        self.text.length(Count::Chars)
    }

    /// What's selected here, as others see it: where it was started and where the caret is,
    /// in characters from the start.
    pub(crate) fn selected_chars(&self) -> (usize, usize) {
        let count = |place| self.text.count(Count::Chars, place);
        (count(self.selection.anchor), count(self.selection.caret))
    }

    /// Others' cursors, to draw. They move with each edit by themselves. Who's new or moved is
    /// named for a while.
    pub(crate) fn set_others(&mut self, others: Vec<Other>, cx: &mut Context<Self>) {
        if self.others == others {
            return;
        }
        let was = std::mem::replace(&mut self.others, others);
        self.named
            .retain(|id, _| self.others.iter().any(|o| o.id == *id));
        let place = |other: &Other| (other.id, other.anchor, other.cursor);
        let moved = self.others.iter().map(place);
        let moved = moved.filter(|now| !was.iter().any(|before| place(before) == *now));
        for (id, ..) in moved.collect::<Vec<_>>() {
            self.name_for_a_while(id, cx);
        }
        cx.notify();
    }

    fn name_for_a_while(&mut self, id: u32, cx: &mut Context<Self>) {
        let passes = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NAMED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.named.remove(&id);
                cx.notify();
            });
        });
        self.named.insert(id, passes);
    }

    /// Where names are shown at others' cursors, as last drawn.
    #[cfg(test)]
    pub(crate) fn flags_for_tests(&self) -> Vec<gpui::Bounds<gpui::Pixels>> {
        self.flags_at.clone()
    }

    /// The name at the cursor of `id` is to be read.
    fn shows_name(&self, id: u32) -> bool {
        self.pointed == Some(id) || self.named.contains_key(&id)
    }

    /// Scroll to the cursor of `id`, and say whose it is. Yours stays where it is.
    pub(crate) fn go_to_other(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let other = self.others.iter().find(|other| other.id == id);
        let Some(at) = other.map(|o| self.text.place(Count::Chars, o.cursor)) else {
            return;
        };
        self.name_for_a_while(id, cx);
        self.scroll_to(at, window);
        cx.notify();
    }

    /// Put in what someone else wrote, made on the text that's here now
    /// ([`DocEdit::past_each_other`] gets it there). What's read stays where it is, the
    /// selection stays on its words, and it's not among what undo takes back. Whether it went
    /// in: one for a longer text doesn't.
    pub(crate) fn apply_theirs(&mut self, edit: &DocEdit, cx: &mut Context<Self>) -> bool {
        if !self.has_room_for(edit) {
            return false;
        }
        if edit.is_empty() {
            return true;
        }
        self.hold();
        let selected = self.selected();
        let marked = (self.marked.clone())
            .map(|m| self.text.count(Count::Chars, m.start)..self.text.count(Count::Chars, m.end));
        self.make(edit);
        let to = |at| self.text.place(Count::Chars, at);
        self.marked = marked
            .map(|m| edit.stretch(m))
            .map(|m| to(m.start)..to(m.end));
        self.pressed = None;
        self.put_selection(&selected.moved(edit));
        self.history.others_wrote(edit);
        cx.emit(Changed);
        cx.notify();
        true
    }

    /// The text is another one than what was written in: nothing in it can be taken back.
    pub(crate) fn forget_undo(&mut self) {
        self.history.forget();
    }

    /// What's selected, as byte offsets into [`Self::text`]; empty at the caret.
    pub(crate) fn selection(&self) -> Range<usize> {
        let count = |place| self.text.count(Count::Bytes, place);
        let range = self.selection.range();
        count(range.start)..count(range.end)
    }

    /// Put `text` in place of what's selected, as [`Self::replace`] does.
    pub(crate) fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.replace(self.selection(), text, cx);
    }

    /// Put `text` in place of `range` (byte offsets), the caret after it, as one step to
    /// undo. Not while an input method composes, as in every field.
    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.marked.is_none() {
            let place = |at| self.text.place(Count::Bytes, at);
            let range = place(range.start)..place(range.end.max(range.start));
            self.write(range, text, None, How::AtOnce, cx);
        }
    }

    /// An input method is composing: nothing else goes in meanwhile.
    pub(crate) fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// The text isn't shown any more, or the keys are elsewhere. An input method ends what it
    /// was composing without telling, so what's there stays, and nothing waits for the rest.
    pub(crate) fn end_composing(&mut self, cx: &mut Context<Self>) {
        self.joiner = None;
        if self.marked.is_some() {
            self.composed();
            cx.notify();
        }
    }

    /// What was being composed is done, with what's there.
    fn composed(&mut self) {
        if let Some(marked) = self.marked.take() {
            let left = self.text.slice(marked);
            self.history.compose_ends(&left);
        }
    }

    /// Remember where the caret is, for something that takes a while to come. The place moves
    /// along with every edit until [`Self::let_go_of_place`].
    pub(crate) fn hold_place(&mut self) {
        let caret = self.selection.range().end;
        self.place = Some(self.text.count(Count::Chars, caret));
    }

    /// The place that's held, as a byte offset into [`Self::text`].
    pub(crate) fn held_place(&self) -> Option<usize> {
        let place = self.text.place(Count::Chars, self.place?);
        Some(self.text.count(Count::Bytes, place))
    }

    pub(crate) fn let_go_of_place(&mut self) {
        self.place = None;
    }

    /// Put `open` and `close` in at `at` (a byte offset), as one step to undo. Nothing goes for
    /// it. With `caret_too` the caret is between them then; or else it, or what's selected,
    /// stays on its words. Not while an input method composes.
    pub(crate) fn put_in(
        &mut self,
        at: usize,
        [open, close]: [&str; 2],
        caret_too: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_composing() {
            return;
        }
        let count = |place| self.text.count(Count::Bytes, place);
        let between = at + open.len();
        let after = match caret_too {
            true => between..between,
            false => {
                let moved = |to: usize| match to < at {
                    true => to,
                    false => to + open.len() + close.len(),
                };
                moved(count(self.selection.anchor))..moved(count(self.selection.caret))
            }
        };
        let place = self.text.place(Count::Bytes, at);
        let text = format!("{open}{close}");
        self.write(place..place, &text, Some(after), How::AtOnce, cx);
    }

    fn selected(&self) -> Selected {
        let (anchor, caret) = self.selected_chars();
        Selected {
            range: anchor.min(caret)..anchor.max(caret),
            reversed: caret < anchor,
        }
    }

    fn put_selection(&mut self, selected: &Selected) {
        let place = |at| self.text.place(Count::Chars, at);
        let (start, end) = (place(selected.range.start), place(selected.range.end));
        self.selection = match selected.reversed {
            true => Selection {
                anchor: end,
                caret: start,
            },
            false => Selection {
                anchor: start,
                caret: end,
            },
        };
        (self.ends_row, self.along) = (false, None);
    }

    /// `edit` is within the text.
    fn has_room_for(&self, edit: &DocEdit) -> bool {
        edit.parts().last().is_none_or(|p| p.end() <= self.chars())
    }

    /// Make `edit`, which is within the text, and give the one that takes it back. What's
    /// kept beside the text by its characters moves along.
    fn make(&mut self, edit: &DocEdit) -> DocEdit {
        let mut back = DocEdit::default();
        // From the last on, so that none moves those before it.
        for part in edit.parts().iter().rev() {
            let place = |at| self.text.place(Count::Chars, at);
            let range = place(part.at)..place(part.end());
            let gone = self.text.slice(range.clone());
            self.text.replace(range, &part.text);
            back = DocEdit::replacing(part.at, part.added(), gone).then(&back);
        }
        for other in &mut self.others {
            other.anchor = edit.place(other.anchor, Stays::Before);
            other.cursor = edit.place(other.cursor, Stays::Before);
        }
        for noted in &mut self.noted {
            noted.words = edit.stretch(noted.words.clone());
        }
        self.held_words = self.held_words.take().map(|words| edit.stretch(words));
        self.found_words = self.found_words.take().map(|words| edit.stretch(words));
        // What's typed there goes on after it.
        self.place = self.place.map(|at| edit.place(at, Stays::Before));
        if let Some(held) = &mut self.held {
            let mut parts = edit.parts().iter();
            // Where what's held was replaced, such as by a page read anew, what replaced it is
            // shown from its start.
            held.at = match parts.find(|p| (p.at..p.end()).contains(&held.at)) {
                Some(replaced) => edit.place(replaced.at, Stays::Before),
                None => edit.place(held.at, Stays::After),
            };
        }
        back
    }

    /// Everything that's written here goes through this: `added` in place of `range`, with
    /// `selected` after it (in bytes from the start), or else the caret behind it. Says whether
    /// it was taken: if not, nothing changed.
    fn write(
        &mut self,
        range: Range<Place>,
        added: &str,
        selected: Option<Range<usize>>,
        how: How,
        cx: &mut Context<Self>,
    ) -> bool {
        let shown = self.without_hidden(&range, added);
        let (range, added, selected) = match &shown {
            Some((range, added, caret)) => (range.clone(), added.as_str(), Some(*caret..*caret)),
            None => (range, added, selected),
        };
        let removed = self.text.slice(range.clone());
        let at = self.text.count(Count::Chars, range.start);
        let edit = DocEdit::replacing(at, removed.chars().count(), added);
        if !self.is_taken(&edit) {
            cx.emit(NotTaken);
            return false;
        }
        let before = self.selected();
        self.make(&edit);
        let place = |at| self.text.place(Count::Bytes, at);
        let (anchor, caret) = match selected {
            Some(selected) => (place(selected.start), place(selected.end)),
            None => {
                let end = (self.text).place(Count::Chars, at + added.chars().count());
                (end, end)
            }
        };
        self.selection = Selection { anchor, caret };
        let change = Change {
            at,
            removed,
            added: added.to_owned(),
        };
        self.history.record(&change, before, self.selected(), how);
        self.wrote(edit, cx);
        true
    }

    /// If `added` in place of `range` leaves characters that nobody sees, what to write instead:
    /// in place of which range, and where the caret is then, in bytes from the start. A server
    /// doesn't take them. That's a joiner whose other half was deleted, or came with a paste, and
    /// a tab, which is four spaces.
    fn without_hidden(
        &self,
        range: &Range<Place>,
        added: &str,
    ) -> Option<(Range<Place>, String, usize)> {
        let clean = |text: &str| {
            let lines = text.split('\n').map(|line| line.replace('\t', "    "));
            let lines: Vec<String> = lines.map(|l| without_hidden_characters(&l)).collect();
            lines.join("\n")
        };
        let first = range.start.paragraph;
        let before = self.text.line(first).get(..range.start.byte)?;
        let after = self.text.line(range.end.paragraph).get(range.end.byte..)?;
        let new = format!("{before}{added}{after}");
        let shown = clean(&new);
        if shown == new {
            return None;
        }
        let caret = clean(&new[..before.len() + added.len()]).len();
        let caret = shown.floor_char_boundary(caret.min(shown.len()));
        let old = format!("{before}{}{after}", self.text.slice(range.clone()));
        let (gone, added) = difference(&old, &shown);
        let start = self.text.count(Count::Bytes, Place::new(first, 0));
        let place = |at| self.text.place(Count::Bytes, start + at);
        let range = place(gone.start)..place(gone.end);
        Some((range, added.to_owned(), start + caret))
    }

    /// `edit` was made here: tell it, and show where.
    fn wrote(&mut self, edit: DocEdit, cx: &mut Context<Self>) {
        (self.ends_row, self.along, self.reveal) = (false, None, true);
        (self.joiner, self.found_words) = (None, None);
        self.stop_dragging();
        if !edit.is_empty() {
            cx.emit(Edited(edit));
            cx.emit(Changed);
        }
        cx.notify();
    }

    /// What a key or an input method replaces, if it doesn't say: what's being composed, or
    /// else the selection.
    fn replaced(&self) -> Range<Place> {
        (self.marked.clone()).unwrap_or_else(|| self.selection.range())
    }

    /// Put `text` in place of `range` by a key: what was being composed is done.
    fn type_over(
        &mut self,
        range: Range<Place>,
        text: &str,
        how: How,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken = self.write(range, text, None, how, cx);
        match taken {
            true => self.marked = None,
            // What it showed last stays, as if it had ended with that.
            false => self.composed(),
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.history.next_undo().cloned();
        self.go_through(History::undo, next, window, cx);
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.history.next_redo().cloned();
        self.go_through(History::redo, next, window, cx);
    }

    /// Take `step`, which makes `next`.
    fn go_through(
        &mut self,
        step: Through,
        next: Option<DocEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = next.filter(|edit| self.has_room_for(edit));
        if next.is_some_and(|edit| !self.is_taken(&edit)) {
            return cx.emit(NotTaken);
        }
        let mut history = std::mem::take(&mut self.history);
        let mut made = None;
        let selected = step(&mut history, &mut |edit| {
            made = Some(edit.clone());
            self.has_room_for(edit).then(|| self.make(edit))
        });
        self.history = history;
        if let (Some(selected), Some(edit)) = (selected, made) {
            self.put_selection(&selected);
            self.wrote(edit, cx);
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_to_list(ListKey::Enter, cx) {
            return;
        }
        let range = self.selection.range();
        let line = &self.text.paragraphs()[range.start.paragraph];
        let next = match line.part {
            // Into another line: that one may have a mark of its own.
            Part::Words if range.start.paragraph == range.end.paragraph => {
                lists::next(&line.text, range.start.byte)
            }
            Part::Words | Part::Fence | Part::Code => None,
        };
        match next.filter(|_| self.marked.is_none()) {
            Some(lists::Next::Point(start)) => {
                self.type_over(range, &format!("\n{start}"), How::AtOnce, window, cx)
            }
            Some(lists::Next::Ends) if range.is_empty() => {
                let line = Place::new(range.start.paragraph, 0)
                    ..Place::new(range.start.paragraph, line.text.len());
                self.type_over(line, "", How::AtOnce, window, cx);
            }
            _ => self.newline(&Newline, window, cx),
        }
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_none() {
            self.type_over(self.selection.range(), "\n", How::Keys, window, cx);
        }
    }

    fn send_now(&mut self, _: &SendNow, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_none() {
            cx.emit(Submit);
        }
    }

    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(Cancel);
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            let text = self.text.slice(self.selection.range());
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            self.copy(&Copy, window, cx);
            self.type_over(self.replaced(), "", How::AtOnce, window, cx);
        }
    }

    /// Text goes in; a picture or files go to the owner, as [`PastedFiles`].
    pub(super) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let files = pasted_files(&item);
        // A program that copies words with a picture of them means the words.
        match item.text() {
            Some(text) if files.is_empty() || !text.trim().is_empty() => {
                // Some programs have line breaks of their own, which would glue words together.
                let text = normalize_pasted(&text, true).replace(OTHER_BREAKS, "\n");
                if !self.is_composing()
                    && let Some(link) = marks::link_to(&self.text(), self.selection(), &text)
                {
                    return self.rewrite(link, cx);
                }
                self.type_over(self.replaced(), &text, How::AtOnce, window, cx);
            }
            _ if !files.is_empty() => cx.emit(PastedFiles(files)),
            _ => {}
        }
    }

    fn key_context(&self) -> gpui::KeyContext {
        let mut context = gpui::KeyContext::default();
        for name in ["TextInput", "multiline", "formatting", PAGE_TEXT] {
            context.add(name);
        }
        let range = self.selection.range();
        let blank = |text: &str| text.trim().is_empty();
        // As in a message: with only spaces selected, there's nothing to format.
        if !range.is_empty() && !blank(&self.text.slice(range)) {
            context.add("selected");
        }
        if self.list_open {
            context.add("takes_tab");
        }
        if self.history.can_undo() {
            context.add("can_undo");
        }
        if self.history.can_redo() {
            context.add("can_redo");
        }
        context
    }

    fn colors(&self) -> (InputColors, RichColors) {
        let t = &self.theme;
        (input_colors(t), RichColors::of(t, t.colors.text))
    }
}

impl Render for TextEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.left.is_none() {
            let keys = self.focus_handle.clone();
            self.left = Some(cx.on_focus_out(&keys, window, |this, _, window, cx| {
                // Behind another window an input method goes on where it was.
                if window.is_window_active() {
                    this.end_composing(cx);
                }
            }));
        }
        let bar = self.render_bar(window, cx);
        let element = div()
            .id("page-text")
            .flex()
            .w_full()
            .key_context(self.key_context())
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(|this, _: &crate::text_input::Tab, _, cx| {
                this.send_to_list(ListKey::Tab, cx);
            }))
            .on_action(cx.listener(Self::send_now))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &FormatBold, _, cx| this.mark(Markup::Bold, cx)))
            .on_action(cx.listener(|this, _: &FormatItalic, _, cx| this.mark(Markup::Italic, cx)))
            .on_action(cx.listener(|this, _: &FormatCode, _, cx| this.mark(Markup::Code, cx)))
            .on_action(cx.listener(|this, _: &FormatLink, _, cx| this.mark(Markup::Link, cx)))
            .on_action(cx.listener(|this, _: &FormatStrike, _, cx| this.mark(Markup::Strike, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_drop(cx.listener(|this, files: &ExternalPaths, window, cx| {
                let at = window.mouse_position();
                this.dropped(files, Some(at), window, cx);
            }))
            .relative()
            .child(element::Text(cx.entity()));
        let element = self.over_names(element).children(bar);
        self.accessible(moves::listen(element, cx), window, cx)
    }
}
