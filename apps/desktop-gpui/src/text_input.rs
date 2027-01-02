//! Text input with IME support: single-line, or multi-line with wrapping.
//!
//! Adapted from the `examples/input.rs` example of the `gpui` 0.3.0 crate
//! (Copyright Zed Industries, Inc., Apache-2.0). Changes from the example:
//! - optional multi-line mode ([`TextInput::multiline`]): text wraps to the width,
//!   Shift+Enter inserts a line break, Up/Down move between rows, pasted line breaks
//!   are kept, and the input grows up to a row limit and then scrolls: to the cursor as it
//!   moves, and with the wheel;
//! - a one-line text wider than its field scrolls sideways to the cursor, and shows its
//!   beginning while the field doesn't have the keys;
//! - Enter emits [`Submit`], Escape emits [`Cancel`], edits emit [`Changed`], moving the
//!   caret or selection without editing emits [`CaretMoved`];
//! - while a list is open over it ([`TextInput::set_list_open`]), ↑ ↓ Home End and Enter
//!   are the list's: they emit [`Navigate`] instead (Tab always does, where the owner
//!   [asked](TextInput::takes_tab) for it);
//! - colors come from the YAPP theme;
//! - message inputs can be [formatted](TextInput::formatted): bold, italic, code and
//!   links show as they will look, markers dimmed, and ⌘B ⌘I ⌘E ⌘K toggle them on a
//!   selection ([`TextInput::format`]); a code block shows in its box, ⌘⇧C is the Code
//!   action with or without a selection, and Enter in a block starts a new line (⌘Enter
//!   sends);
//! - a faint [ghost](TextInput::set_ghost) after the text (a command's usage), and
//!   ⌫ at the very start reported to an owner that asks ([`BackspaceAtStart`]);
//! - what's done can be undone and redone ([`history`]), as long as the text is the same
//!   one: [`TextInput::set_text`] and [`TextInput::clear`] begin another;
//! - a public API ([`TextInput::new`], [`TextInput::text`], [`TextInput::clear`]);
//! - the demo wrapper and its `main` are removed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::ops::Range;
use std::time::{Duration, Instant};

use std::path::PathBuf;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardEntry, ClipboardItem, ContentMask, Context, CursorStyle,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, GlobalElementId, Hsla, Image, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, SharedString, Size, Style, Task, TextRun, TruncateFrom,
    UTF16Selection, Window, actions, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::*;

pub(crate) mod a11y;
#[cfg(test)]
mod caret_tests;
mod dragging;
pub(crate) mod history;
#[cfg(test)]
mod one_line_tests;
mod scrolling;
mod short_emoji;
#[cfg(test)]
mod short_emoji_tests;
#[cfg(test)]
mod undo_tests;
#[cfg(test)]
mod word_tests;

use crate::motion::{self, Moving};
use crate::text_layout::{
    LaidLine, Layout, MeasureKey, TextMetrics, block_quad, code_quads, lay_out, runs_for,
    selection_quads,
};
use crate::text_model::{
    BULLET, Mask, line_for_offset, line_starts, normalize_pasted, whole, word_range,
};
use crate::theme::Theme;
use yapp_client_core::composer::ListKey;
use yapp_client_core::format::{self, Format};

use self::history::{Change, History, How, Selected, Through};
use crate::rich_text::{RichColors, code_ranges, styled_runs, underlined};
use crate::ui::in_view::has_keys_at;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Enter,
        SendNow,
        Escape,
        Newline,
        Up,
        Down,
        SelectUp,
        SelectDown,
        Undo,
        Redo,
        Tab,
        BackTab,
        FormatBold,
        FormatItalic,
        FormatCode,
        FormatLink,
    ]
);

/// Enter was pressed (not while composing with an IME).
pub struct Submit;
/// Escape was pressed.
pub struct Cancel;
/// The text changed.
pub struct Changed;
/// The caret or selection moved without the text changing.
pub struct CaretMoved;
/// A key for the list open over the input (#142): Tab in an input whose owner
/// [asked](TextInput::takes_tab) (others leave it to their form), and ↑ ↓ Home End Enter while a list is open.
pub struct Navigate(pub ListKey);
/// Images or files were pasted into an input that [accepts files](TextInput::accepts_files).
pub struct PastedFiles(pub Vec<PastedFile>);
/// ⌫ with the caret at the very start and nothing selected, in an input whose owner
/// [asked](TextInput::set_reports_start) (a command's chip sits before the text).
pub struct BackspaceAtStart;
/// ⇧Tab in an input whose owner [asked](TextInput::set_reports_start): a command's
/// options are pills to step back through.
pub struct BackTabbed;

/// One thing pasted that is a file rather than text.
#[derive(Debug, Clone, PartialEq)]
pub enum PastedFile {
    /// A file copied in a file manager.
    Path(PathBuf),
    /// Image data, such as an image copied in a web browser or a screenshot.
    Image(Image),
}

/// The files in a clipboard item; empty if it holds only text.
pub fn pasted_files(item: &ClipboardItem) -> Vec<PastedFile> {
    let mut files = Vec::new();
    for entry in &item.entries {
        match entry {
            ClipboardEntry::Image(image) => files.push(PastedFile::Image(image.clone())),
            ClipboardEntry::ExternalPaths(paths) => {
                files.extend(paths.paths().iter().cloned().map(PastedFile::Path))
            }
            ClipboardEntry::String(_) => {}
        }
    }
    files
}
/// Up was pressed with nothing typed (the composer edits your last message).
pub struct EmptyUp;

/// Colors the input paints with.
/// One line of a message box (the composer, an edit), and the icon buttons beside it: the
/// same height, so the icons and the first line of text share a centre line.
pub const MESSAGE_ROW: f32 = 22.0;

#[derive(Clone, Copy, PartialEq)]
pub struct InputColors {
    pub text: Hsla,
    pub placeholder: Hsla,
    pub cursor: Hsla,
    pub selection: Hsla,
}

impl EventEmitter<Submit> for TextInput {}
impl EventEmitter<Navigate> for TextInput {}
impl EventEmitter<Cancel> for TextInput {}
impl EventEmitter<Changed> for TextInput {}
impl EventEmitter<CaretMoved> for TextInput {}
impl EventEmitter<EmptyUp> for TextInput {}
impl EventEmitter<PastedFiles> for TextInput {}
impl EventEmitter<BackspaceAtStart> for TextInput {}
impl EventEmitter<BackTabbed> for TextInput {}

pub struct TextInput {
    colors: InputColors,
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    /// How much of the placeholder is seen, if it comes softly.
    placeholder_seen: Option<Moving>,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    history: History,
    last_layout: Option<Layout>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    /// The word a double-click took, while it's held down: a drag goes on from all of it.
    held_word: Option<Range<usize>>,
    /// A drag held past an edge (see `dragging.rs`).
    dragging_on: Option<Task<()>>,
    multiline: bool,
    /// Password input: shown as bullets, never copied to the clipboard.
    masked: bool,
    max_rows: usize,
    /// How far the text is scrolled: up with several rows, sideways with one.
    scroll: Point<Pixels>,
    /// `None` to bring the caret into view at the next frame (see `scrolling.rs`).
    revealed: Option<scrolling::Revealed>,
    /// Pasting images or files emits [`PastedFiles`] instead of inserting text.
    accepts_files: bool,
    /// What assistive technology calls the field; its placeholder when `None`.
    label: Option<SharedString>,
    /// A list is open over it: ↑ ↓ Home End and Enter move in it (see [`Navigate`]).
    list_open: bool,
    /// The text-run nodes of the last accessibility tree, to read positions a screen
    /// reader sends back (see `a11y.rs`).
    a11y_runs: a11y::RunIds,
    /// A message input: formatting shows as it will look, in these colours.
    formatting: Option<RichColors>,
    /// Faint words after the text (in place of the placeholder while it's empty).
    ghost: Option<SharedString>,
    /// ⌫ at the very start goes to the owner ([`BackspaceAtStart`]).
    reports_start: bool,
    takes_tab: bool,
    /// A word added to its key context, so bindings can be for this kind of input only
    /// (`Composer`: a message composer, whose ⇧Tab goes to its message list).
    kind: Option<&'static str>,
    /// Turns `:)` into its emoji as you write, if the field does (`short_emoji.rs`).
    short: short_emoji::Short,
}

impl TextInput {
    /// The mask when this is a password input. Layout positions are in displayed
    /// offsets; [`Self::shown`] and [`Self::real`] convert.
    fn mask(&self) -> Option<Mask> {
        self.masked.then(|| Mask::new(&self.content))
    }

    fn shown(&self, real: usize) -> usize {
        self.mask().map_or(real, |m| m.shown_offset(real))
    }

    fn real(&self, shown: usize) -> usize {
        self.mask().map_or(shown, |m| m.real_offset(shown))
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.select_everything(window, cx);
    }

    /// Mark all of it, for typing over.
    pub fn select_everything(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    /// Home/End go to the start/end of the current hard line (the whole text when
    /// single-line).
    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_to_list(ListKey::Home, cx) {
            return;
        }
        let starts = line_starts(&self.content);
        let line = line_for_offset(&starts, self.cursor_offset());
        self.move_to(starts[line], window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_to_list(ListKey::End, cx) {
            return;
        }
        let starts = line_starts(&self.content);
        let line = line_for_offset(&starts, self.cursor_offset());
        let end = starts
            .get(line + 1)
            .map_or(self.content.len(), |next| next - 1);
        self.move_to(end, window, cx);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        }
    }

    /// The offset one visual row above (`rows = -1`) or below (`rows = 1`) the cursor, at
    /// the same x; the text's start or end when there is no such row.
    fn vertical_target(&self, rows: f32) -> usize {
        let Some(layout) = self.last_layout.as_ref() else {
            return self.cursor_offset();
        };
        let p = layout.position_for(self.shown(self.cursor_offset()));
        let y = p.y + layout.line_height * (rows + 0.5);
        if y < px(0.) {
            0
        } else if y >= layout.height {
            self.content.len()
        } else {
            self.real(layout.index_for(point(p.x, y)))
        }
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_to_list(ListKey::Up, cx) {
            return;
        }
        if self.content.is_empty() {
            cx.emit(EmptyUp);
            return;
        }
        self.move_to(self.vertical_target(-1.), window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_to_list(ListKey::Down, cx) {
            return;
        }
        self.move_to(self.vertical_target(1.), window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical_target(-1.), window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical_target(1.), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.give_back_short(window, cx) {
            return;
        }
        let mut range = self.replaced_range(None);
        if range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev && self.reports_start && self.marked_range.is_none() {
                cx.emit(BackspaceAtStart);
                return;
            }
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            range = prev..self.cursor_offset();
        }
        let word = self.word_after(&range, "");
        self.type_over(range, "", window, cx);
        self.short.word = word;
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        let mut range = self.replaced_range(None);
        if range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            range = self.cursor_offset()..next;
        }
        self.type_over(range, "", window, cx)
    }

    /// Take back the last thing done to the text, or do it again ([`history`]).
    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.go_through(History::undo, window, cx);
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.go_through(History::redo, window, cx);
    }

    /// Take a `step` in the history, and select what it says.
    fn go_through(&mut self, step: Through, window: &mut Window, cx: &mut Context<Self>) {
        let mut content = self.content.to_string();
        let selected = step(&mut self.history, &mut |edit| {
            let back = edit.undoing(&content).ok()?;
            content = edit.apply(&content).ok()?;
            Some(back)
        });
        let Some(Selected { range, reversed }) = selected else {
            return cx.notify();
        };
        self.put(content.into(), 0..0);
        self.select(self.byte_of(range.start)..self.byte_of(range.end), reversed);
        self.revealed = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Changed);
        cx.notify();
    }

    /// The byte of the character that is `chars` from the start.
    fn byte_of(&self, chars: usize) -> usize {
        let at = self.content.char_indices().nth(chars);
        at.map_or(self.content.len(), |(at, _)| at)
    }

    /// What a key or an input method replaces: `range_utf16` if it says, else what's being
    /// composed, else the selection.
    fn replaced_range(&self, range_utf16: Option<&Range<usize>>) -> Range<usize> {
        let said = range_utf16.map(|range| self.range_from_utf16(range));
        let range = said.or(self.marked_range.clone());
        range.unwrap_or(self.selected_range.clone())
    }

    /// Put `text` in place of `range` by a key: what was being composed is done.
    fn type_over(
        &mut self,
        range: Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.splice_in(range, text, None, How::Keys);
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Changed);
        cx.notify();
    }

    /// Replace `range` with `text`, and remember it for undo. `selection` is selected after,
    /// or else the caret is behind `text`. Whether there is such a range.
    fn splice_in(
        &mut self,
        range: Range<usize>,
        text: &str,
        selection: Option<Range<usize>>,
        how: How,
    ) -> bool {
        let spliced = crate::text_model::splice(&self.content, range.clone(), text);
        let Some((content, end)) = spliced else {
            return false;
        };
        let change = Change {
            at: self.content[..range.start].chars().count(),
            removed: self.content[range].to_owned(),
            added: text.to_owned(),
        };
        let before = self.selected();
        self.put(content.into(), selection.unwrap_or(end..end));
        self.history.record(&change, before, self.selected(), how);
        true
    }

    fn selected(&self) -> Selected {
        let Range { start, end } = self.selected_range;
        let before = self.content[..start].chars().count();
        Selected {
            range: before..before + self.content[start..end].chars().count(),
            reversed: self.selection_reversed,
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.request_virtual_keyboard();
        self.is_selecting = true;
        self.held_word = None;
        if event.click_count > 1 && !event.modifiers.shift {
            return self.select_around(event, window, cx);
        }

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    /// The second press in a row selects the word there, a third everything, as in a
    /// message. Hidden text goes as a whole: its words are as secret as the rest.
    fn select_around(
        &mut self,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let around = match press.click_count == 2 && !self.masked {
            true => {
                let at = self.offset_at(press.position, Layout::character_at);
                word_range(&self.content, at)
            }
            false => 0..self.content.len(),
        };
        self.held_word = Some(around.clone());
        self.move_to(around.start, window, cx);
        self.select_to(around.end, window, cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.drag_ends();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // With one row it's heard in the whole window (`dragging.rs`).
        if self.is_selecting && self.multiline {
            self.drag_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let files = pasted_files(&item);
        let is_only_text = files.is_empty();
        if self.accepts_files && !is_only_text {
            cx.emit(PastedFiles(files));
            return;
        }
        if let Some(text) = item.text() {
            let text = normalize_pasted(&text, self.multiline);
            let selection = self.selected_range.clone();
            // An address over words makes them a link.
            if is_only_text && self.apply(cx, |now| format::link_over(now, selection, &text)) {
                window.notify_text_input_changed(&self.focus_handle);
                return;
            }
            self.put_at_once(&text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.put_at_once("", window, cx)
        }
    }

    /// Put `text` in place of what's selected, as a step of its own.
    fn put_at_once(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.splice_in(self.replaced_range(None), text, None, How::AtOnce);
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Changed);
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.select(offset..offset, false);
        self.history.close();
        self.revealed = None;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.emit(CaretMoved);
        cx.notify()
    }

    /// The text is `content` from now on, with `selection` in it. All that changes the text
    /// goes through here: a mouse button still down has nothing left to select from, as what it
    /// held, and the places on screen, are those of the text before.
    fn put(&mut self, content: SharedString, selection: Range<usize>) {
        self.content = content;
        self.drag_ends();
        self.select(selection, false);
    }

    /// `range` is selected, with the caret at its start if `reversed`. All that selects goes
    /// through here: whatever is asked for, what's selected is in the text and cuts no character.
    fn select(&mut self, range: Range<usize>, reversed: bool) {
        let start = self.content.floor_char_boundary(range.start);
        let end = self.content.floor_char_boundary(range.end);
        self.selected_range = start..end.max(start);
        self.selection_reversed = reversed;
        self.short.forget();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        self.offset_at(position, Layout::index_for)
    }

    /// The offset at `position` in the window, as `within` finds it in the layout.
    fn offset_at(
        &self,
        position: Point<Pixels>,
        within: fn(&Layout, Point<Pixels>) -> usize,
    ) -> usize {
        if self.content.is_empty() {
            return 0;
        }

        let (Some(bounds), Some(layout)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if !self.multiline {
            // Above it or under it is the same row.
            let position = point(position.x, bounds.center().y);
            let at = within(layout, self.to_content(position, bounds));
            return whole(&self.content, self.real(at));
        }
        if position.y < bounds.top() && self.scroll.y <= px(0.) {
            return 0;
        }
        if position.y > bounds.bottom()
            && bounds.top() + layout.height - self.scroll.y <= bounds.bottom()
        {
            return self.content.len();
        }
        // The text may have changed since it was drawn.
        let at = within(layout, self.to_content(position, bounds));
        whole(&self.content, self.real(at))
    }

    /// Window coordinates to content coordinates (scrolling applied).
    fn to_content(&self, p: Point<Pixels>, bounds: &Bounds<Pixels>) -> Point<Pixels> {
        p - bounds.origin + self.scroll
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let from = match self.selection_reversed {
            true => self.selected_range.end,
            false => self.selected_range.start,
        };
        let back = offset < from || offset == from && self.selection_reversed;
        self.select(from.min(offset)..from.max(offset), back);
        self.history.close();
        self.revealed = None;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.emit(CaretMoved);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn reset(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.put("".into(), 0..0);
        self.history.forget();
        self.marked_range = None;
        self.last_layout = None;
        self.last_bounds = None;
        self.scroll = Point::default();
        self.revealed = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }
}

impl TextInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        colors: InputColors,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            colors,
            // A tab stop, so Tab reaches it in dialogs that walk their controls (#118).
            focus_handle: cx.focus_handle().tab_stop(true),
            content: "".into(),
            placeholder: placeholder.into(),
            placeholder_seen: None,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            history: History::default(),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            held_word: None,
            dragging_on: None,
            multiline: false,
            masked: false,
            max_rows: 1,
            scroll: Point::default(),
            revealed: None,
            accepts_files: false,
            label: None,
            a11y_runs: Default::default(),
            list_open: false,
            formatting: None,
            ghost: None,
            reports_start: false,
            takes_tab: false,
            kind: None,
            short: Default::default(),
        }
    }

    /// Add `kind` to its key context ([`TextInput::kind`]).
    pub fn of_kind(mut self, kind: &'static str) -> Self {
        self.kind = Some(kind);
        self
    }

    /// Multi-line mode: wraps, keeps line breaks, grows up to `max_rows` rows, then scrolls.
    /// Pasted images and files go to the owner as [`PastedFiles`].
    pub fn accepts_files(mut self) -> Self {
        self.accepts_files = true;
        self
    }

    pub fn multiline(mut self, max_rows: usize) -> Self {
        self.multiline = true;
        self.max_rows = max_rows.max(1);
        self
    }

    /// Tab goes to the owner, as [`Navigate`], for its suggestions. In any other input it
    /// goes on to the next control.
    pub fn takes_tab(mut self) -> Self {
        self.takes_tab = true;
        self
    }

    /// A message input: bold, italic, code and links show as they will look (markers
    /// dimmed, so the caret and the text never disagree), and can be toggled on a
    /// selection ([`TextInput::format`]).
    pub fn formatted(mut self, colors: RichColors) -> Self {
        self.formatting = Some(colors);
        self
    }

    #[cfg(test)]
    pub(crate) fn drawn_in(&self) -> (Hsla, Option<RichColors>) {
        (self.colors.text, self.formatting)
    }

    /// New colours for the formatting (the theme changed); nothing for a plain input.
    pub fn set_formatting(&mut self, colors: RichColors, cx: &mut Context<Self>) {
        if self.formatting.is_some() {
            self.formatting = Some(colors);
            cx.notify();
        }
    }

    /// Start with `text`, cursor at the end.
    pub fn with_text(mut self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        let end = text.len();
        self.put(text, end..end);
        self
    }

    /// Another text (cursor at the end): what was done to the one before can't be undone.
    /// Not while the IME composes.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        if self.marked_range.is_some() {
            return;
        }
        let text = text.into();
        if text == self.content {
            return;
        }
        let end = text.len();
        self.put(text, end..end);
        self.history.forget();
        cx.emit(Changed);
        cx.notify();
    }

    /// Whether something was done to the text that can be undone or redone.
    pub(crate) fn has_history(&self) -> bool {
        self.history.can_undo() || self.history.can_redo()
    }

    /// What shows while it's empty.
    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = text.into();
        cx.notify();
    }

    /// The words of the empty field come softly, a moment after what was there went.
    pub(crate) fn placeholder_comes(&mut self, cx: &mut Context<Self>) {
        const AFTER: Duration = Duration::from_millis(120);
        if !cx.reduce_motion() {
            let begins = cx.background_executor().now() + AFTER;
            let mut seen = Moving::share(0.0, begins);
            seen.go(1.0, motion::WORDS, begins);
            self.placeholder_seen = Some(seen);
            cx.notify();
        }
    }

    /// How much of the empty field's words is seen, from 0 to 1.
    pub(crate) fn placeholder_at(&self, now: Instant) -> f32 {
        (self.placeholder_seen).map_or(1.0, |seen| seen.at(now).clamp(0.0, 1.0))
    }

    /// Faint words after the text, or in place of the placeholder while it's empty:
    /// what a command takes, after what's typed of it. `None` takes them away.
    pub fn set_ghost(&mut self, ghost: Option<SharedString>, cx: &mut Context<Self>) {
        if self.ghost != ghost {
            self.ghost = ghost;
            cx.notify();
        }
    }

    /// Whether ⌫ at the very start goes to the owner ([`BackspaceAtStart`]) instead of
    /// the bell.
    pub fn set_reports_start(&mut self, reports: bool) {
        self.reports_start = reports;
    }

    /// Password mode: bullets on screen, no copy or cut.
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Start or stop hiding what's typed ([`Self::masked`]).
    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        if self.masked != masked {
            self.masked = masked;
            cx.notify();
        }
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Where the cursor is, as a byte offset into [`TextInput::text`].
    pub fn cursor(&self) -> usize {
        self.cursor_offset()
    }

    /// What's selected, as byte offsets into [`TextInput::text`]; empty at the caret.
    pub fn selection(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    /// Where the selection starts on screen (the top left of its first row, in window
    /// coordinates), as of the last frame; `None` with nothing selected.
    pub fn selection_origin(&self) -> Option<Point<Pixels>> {
        if self.selected_range.is_empty() {
            return None;
        }
        let (layout, bounds) = (self.last_layout.as_ref()?, self.last_bounds?);
        let at = layout.position_for(self.shown(self.selected_range.start));
        Some(bounds.origin + in_view(at - self.scroll, bounds.size))
    }

    /// Where the caret is on screen, from the window's left, as of the last frame.
    pub(crate) fn caret_at(&self) -> Option<Pixels> {
        let (layout, bounds) = (self.last_layout.as_ref()?, self.last_bounds?);
        let at = layout.position_for(self.shown(self.cursor_offset()));
        Some(bounds.origin.x + in_view(at - self.scroll, bounds.size).x)
    }

    /// Where its text is on screen, as of the last frame.
    pub(crate) fn drawn_at(&self) -> Option<Bounds<Pixels>> {
        self.last_bounds
    }

    /// Toggle `format` on the selection: wrap it in markers, or take them off; what
    /// was selected stays selected (a new link selects its address, to type). Code is
    /// the one Code action ([`format::code`]): inline on part of a line, a block over
    /// lines or with nothing selected. Only in a formatted input, and not while an IME
    /// composes.
    pub fn format(&mut self, format: Format, cx: &mut Context<Self>) {
        let selection = self.selected_range.clone();
        self.apply(cx, |text| match format {
            Format::Code => format::code(text, selection),
            other => format::toggle(text, selection, other),
        });
    }

    /// Make the selection a code block, even on one line; with nothing selected, start
    /// one on a line of its own with the caret inside.
    pub fn code_block(&mut self, cx: &mut Context<Self>) {
        let selection = self.selected_range.clone();
        self.apply(cx, |text| format::code_block(text, selection));
    }

    /// Put in what `change` makes of the text, with its selection, if it makes anything.
    /// Whether it did: never in a field without formatting, nor while an IME composes.
    fn apply(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&str) -> Option<format::Toggled>,
    ) -> bool {
        if self.formatting.is_none() || self.marked_range.is_some() {
            return false;
        }
        let Some(done) = change(&self.content) else {
            return false;
        };
        let (range, text) = crate::text_model::difference(&self.content, &done.text);
        self.splice_in(range, text, Some(done.selection), How::AtOnce);
        cx.emit(Changed);
        cx.notify();
        true
    }

    fn format_bold(&mut self, _: &FormatBold, _: &mut Window, cx: &mut Context<Self>) {
        self.format(Format::Bold, cx)
    }

    fn format_italic(&mut self, _: &FormatItalic, _: &mut Window, cx: &mut Context<Self>) {
        self.format(Format::Italic, cx)
    }

    fn format_code(&mut self, _: &FormatCode, _: &mut Window, cx: &mut Context<Self>) {
        self.format(Format::Code, cx)
    }

    fn format_link(&mut self, _: &FormatLink, _: &mut Window, cx: &mut Context<Self>) {
        self.format(Format::Link, cx)
    }

    /// Type `text` at the cursor, replacing any selection.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.replace(self.selected_range.clone(), text, cx)
    }

    /// Put `open` before and `close` after the selection (or the caret), the caret then
    /// after what was selected, between them: a code block's fences. Not while the IME
    /// composes.
    pub fn insert_pair(&mut self, open: &str, close: &str, cx: &mut Context<Self>) {
        if self.marked_range.is_some() {
            return;
        }
        let range = self.selected_range.clone();
        let Some(inner) = self.content.get(range.clone()) else {
            return;
        };
        let wrapped = format!("{open}{inner}{close}");
        let caret = range.start + open.len() + inner.len();
        self.splice_in(range, &wrapped, Some(caret..caret), How::AtOnce);
        cx.emit(Changed);
        cx.notify();
    }

    /// Replace `range` (byte offsets) with `text`, cursor after it, as if typed. Not
    /// while the IME composes, nor for a range that isn't in the text.
    pub fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.marked_range.is_some() {
            return;
        }
        if self.splice_in(range, text, None, How::AtOnce) {
            cx.emit(Changed);
            cx.notify();
        }
    }

    /// Empty the input (also tells the IME, which may hold composition state).
    pub fn clear(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.reset(window, cx);
        cx.emit(Changed);
    }

    pub fn set_colors(&mut self, colors: InputColors, cx: &mut Context<Self>) {
        self.colors = colors;
        cx.notify();
    }

    /// Take the dark or the light theme's colours, if it has the other's: the appearance
    /// changed, and not everyone who holds an input hears of it.
    fn follow_theme(&mut self, dark: bool) {
        use crate::shell::{input_colors, rich_colors};
        let (other, now) = (Theme::load(!dark), Theme::load(dark));
        if self.colors == input_colors(&other) {
            self.colors = input_colors(&now);
        }
        if self.formatting == Some(rich_colors(&other)) {
            self.formatting = Some(rich_colors(&now));
        }
    }

    /// Whether a list is open over it, so ↑ ↓ Home End and Enter go to the list.
    pub fn set_list_open(&mut self, open: bool) {
        self.list_open = open;
    }

    /// Send `key` to the list open over the input, if there is one (not while composing
    /// with an IME). Returns whether it went there.
    fn send_to_list(&mut self, key: ListKey, cx: &mut Context<Self>) -> bool {
        let to_list = self.list_open && self.marked_range.is_none();
        if to_list {
            cx.emit(Navigate(key));
        }
        to_list
    }

    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(Navigate(ListKey::Tab));
    }

    fn back_tab(&mut self, _: &BackTab, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(BackTabbed);
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.is_some() || self.send_to_list(ListKey::Enter, cx) {
            return;
        }
        if self.in_code_block() {
            self.replace_text_in_range(None, "\n", window, cx);
        } else {
            cx.emit(Submit);
        }
    }

    /// ⌘Enter: send, even from inside a code block.
    fn send_now(&mut self, _: &SendNow, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.is_none() && !self.send_to_list(ListKey::Enter, cx) {
            cx.emit(Submit);
        }
    }

    /// Whether the caret is in a code block of a formatted multi-line input, where
    /// Enter starts a new line.
    pub fn in_code_block(&self) -> bool {
        self.multiline
            && self.formatting.is_some()
            && format::in_code_block(&self.content, self.cursor_offset())
    }

    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(Cancel);
    }
}

/// Set as you write in any text box. An input method does so without a key that the app hears.
pub(crate) struct YouWrote;

impl gpui::Global for YouWrote {}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        if self.masked {
            // The IME gets bullets, never the password; same UTF-16 length.
            let len = range_utf16.len();
            return Some(std::iter::repeat_n(BULLET, len).collect());
        }
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(self.range_from_utf16(&range_utf16), false);
        self.history.close();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(marked) = self.marked_range.take() {
            self.history.compose_ends(&self.content[marked]);
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.set_global(YouWrote);
        let range = self.replaced_range(range_utf16.as_ref());
        let word = self.word_after(&range, new_text);
        self.type_over(range, new_text, window, cx);
        self.short.word = word;
        if matches!(new_text, " " | "\n") {
            self.turn_short(new_text.len(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.replaced_range(range_utf16.as_ref());
        let word = self.word_after(&range, new_text);
        self.splice_in(range.clone(), new_text, None, How::Composing);
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
            self.history.compose_ends("");
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        if let Some(selected) = new_selected_range_utf16 {
            let within = |at: usize| insertion_start_utf16 + at.min(inserted_length_utf16);
            let selected = self.range_from_utf16(&(within(selected.start)..within(selected.end)));
            self.select(selected, false);
        }
        self.short.word = word;

        cx.set_global(YouWrote);
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        if range.end > self.content.len() {
            return None;
        }
        let origin = bounds.origin - self.scroll;
        let start = layout.position_for(self.shown(range.start));
        let end = layout.position_for(self.shown(range.end));
        // A range spanning rows is reported as its first row: enough for the IME's
        // candidate window, which is what asks.
        let end_x = if end.y == start.y {
            end.x
        } else {
            bounds.size.width
        };
        let (from, to) = (
            origin + start,
            origin + point(end_x, start.y + layout.line_height),
        );
        if self.multiline {
            return Some(Bounds::from_corners(from, to));
        }
        // What's scrolled out of sight is at the edge, not over what's beside the field.
        let seen = |x: Pixels| x.clamp(bounds.left(), bounds.right());
        Some(Bounds::from_corners(
            point(seen(from.x), from.y),
            point(seen(to.x), to.y),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds?;
        bounds.localize(&point)?;
        let layout = self.last_layout.as_ref()?;
        let utf8_index = self.real(layout.index_for(self.to_content(point, &bounds)));
        Some(self.offset_to_utf16(utf8_index))
    }
}
struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    lines: Vec<LaidLine>,
    content_height: Pixels,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
    /// The code blocks' boxes, behind their rows, and those behind code among words.
    blocks: Vec<PaintQuad>,
    /// The ghost after the text, shaped, and where it starts in content coordinates.
    ghost: Option<(gpui::ShapedLine, Point<Pixels>)>,
}

/// How wide the caret is.
const CARET: f32 = 2.0;

/// Where the caret is drawn, `at` being its place in the text and `origin` the text's: before
/// a row's first letter it's in the margin beside it, not over it, as far as there's room
/// within `seen`, what the things around the field let be seen.
fn caret_place(at: Point<Pixels>, origin: Point<Pixels>, seen: Bounds<Pixels>) -> Point<Pixels> {
    let place = origin + at;
    if at.x > px(0.) {
        return place;
    }
    let beside = (place.x - px(CARET)).max(seen.left()).min(place.x);
    point(beside, place.y)
}

/// `at`, or the nearest place to it in a field this `size`.
fn in_view(at: Point<Pixels>, size: Size<Pixels>) -> Point<Pixels> {
    point(
        at.x.min(size.width).max(px(0.)),
        at.y.min(size.height).max(px(0.)),
    )
}

/// The room between the end of the text and its ghost.
const GHOST_GAP: f32 = 8.0;

/// What the input displays: its text (bullets for a password), or the placeholder (its
/// ghost, if it has one) when empty.
fn display(input: &TextInput) -> (SharedString, Hsla) {
    if input.content.is_empty() {
        let shown = input.ghost.clone().unwrap_or(input.placeholder.clone());
        (shown, input.colors.placeholder)
    } else if let Some(mask) = input.mask() {
        (mask.text().into(), input.colors.text)
    } else {
        (input.content.clone(), input.colors.text)
    }
}

/// The runs `text` (what [`display`] shows, in `color`) is shaped with: formatted
/// when the input is and holds text of its own, the IME's `marked` range underlined.
fn text_runs(
    input: &TextInput,
    text: &str,
    color: Hsla,
    font: gpui::Font,
    marked: Option<&Range<usize>>,
) -> Vec<TextRun> {
    match input.formatting {
        Some(colors) if !input.content.is_empty() && !input.masked => {
            underlined(styled_runs(&format::segments(text), &font, &colors), marked)
        }
        _ => runs_for(text.len(), font, color, marked),
    }
}

/// Whether only a hint shows that stays on one line, cut where there's no room: a one-line
/// field's, and a message box's, which names the channel.
fn is_short_hint(input: &TextInput) -> bool {
    (input.formatting.is_some() || !input.multiline) && input.content.is_empty()
}

/// `text` on one line, cut with "…" where it's wider than `width`.
fn cut_to(text: SharedString, width: Pixels, window: &Window) -> SharedString {
    let font = window.text_style().font();
    let size = TextMetrics::of(window).font_size;
    let runs = runs_for(text.len(), font.clone(), gpui::black(), None);
    let mut wrapper = window.text_system().line_wrapper(font, size);
    let (cut, _) = wrapper.truncate_line(text, width, "…", &runs, TruncateFrom::End);
    cut
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let input = self.input.read(cx);
        if !input.multiline {
            style.size.height = window.line_height().into();
            return (window.request_layout(style, [], cx), ());
        }
        if is_short_hint(input) {
            style.size.height = TextMetrics::of(window).line_height.into();
            return (window.request_layout(style, [], cx), ());
        }
        // Height follows the wrapped text, up to `max_rows` rows.
        let (text, color) = display(input);
        let runs = text_runs(input, &text, color, window.text_style().font(), None);
        let max_rows = input.max_rows;
        let key = MeasureKey::new(text.clone(), max_rows, window);
        let metrics = key.metrics();
        let layout_id = window.request_keyed_measured_layout(
            style,
            key,
            move |known, available, window, _cx| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let (_, height) = lay_out(text.clone(), &runs, width, metrics, window);
                Size {
                    width: width.unwrap_or_default(),
                    height: height.min(metrics.line_height * max_rows),
                }
            },
        );
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let colors = input.colors;
        let selected_range =
            input.shown(input.selected_range.start)..input.shown(input.selected_range.end);
        let cursor = input.shown(input.cursor_offset());
        let marked_range =
            (input.marked_range.as_ref()).map(|r| input.shown(r.start)..input.shown(r.end));
        let multiline = input.multiline;
        let (mut text, mut color) = display(input);
        let now = cx.background_executor().now();
        let comes = (input.placeholder_seen).is_some_and(|seen| seen.moves(now));
        if comes && input.content.is_empty() {
            color = color.opacity(input.placeholder_at(now));
            crate::wake::again(window);
        }
        let short_hint = is_short_hint(input);
        if short_hint {
            text = cut_to(text, bounds.size.width, window);
        }
        let shown_len = input.shown(input.content.len());
        let runs = text_runs(
            input,
            &text,
            color,
            window.text_style().font(),
            marked_range.as_ref(),
        );
        let wrap = (multiline && !short_hint).then_some(bounds.size.width);
        let metrics = TextMetrics::of(window);
        let (lines, content_height) = lay_out(text, &runs, wrap, metrics, window);
        let line_height = window.line_height();
        let layout = Layout {
            lines,
            line_height,
            height: content_height,
        };
        let ghost = ghost_after(input, &layout, bounds.size.width, metrics, window);
        // Code blocks get a box while they're written, as they will in the message.
        let block_rows: Vec<(Range<usize>, Hsla)> = match input.formatting {
            Some(rich) if !input.content.is_empty() && !input.masked => {
                (format::code_blocks(&input.content).into_iter())
                    .map(|b| {
                        let rows = input.shown(b.range.start)..input.shown(b.range.end);
                        (rows, rich.block_fill)
                    })
                    .collect()
            }
            _ => Vec::new(),
        };

        let code = (input.formatting)
            .filter(|_| !input.content.is_empty() && !input.masked)
            .map(|rich| {
                (
                    code_ranges(&format::segments(&input.content)),
                    rich.code_fill,
                )
            });

        let cursor_pos = layout.position_for(cursor);
        let caret = Bounds::new(cursor_pos, size(px(CARET), line_height));
        let end = layout.position_for(shown_len).x.max(cursor_pos.x) + px(CARET);
        let content = size(end, content_height);
        let has_keys = input.focus_handle.is_focused(window);
        let now = scrolling::Revealed {
            caret: cursor,
            text: input.content.clone(),
            size: bounds.size,
        };
        let moved = has_keys && input.revealed.as_ref() != Some(&now);
        let scroll = self.input.update(cx, |input, _| {
            input.scroll_to_show(now, caret, content, has_keys)
        });
        let origin = bounds.origin - scroll;
        // What it's in may have to scroll as well.
        if has_keys {
            has_keys_at(caret + origin, window, cx);
        }
        if moved {
            window.request_autoscroll(caret + origin);
        }

        let mut blocks: Vec<_> = (block_rows.into_iter())
            .map(|(rows, fill)| block_quad(&layout, rows, origin, bounds.size.width, fill))
            .collect();
        if let Some((code, fill)) = code {
            blocks.extend(code_quads(&layout, code, origin, fill));
        }
        let (selections, cursor) = if selected_range.is_empty() {
            let place = caret_place(caret.origin, origin, window.content_mask().bounds);
            let quad = fill(Bounds::new(place, caret.size), colors.cursor);
            (Vec::new(), Some(quad))
        } else {
            let quads = selection_quads(
                &layout,
                selected_range,
                origin,
                bounds.size.width,
                colors.selection,
            );
            (quads, None)
        };
        PrepaintState {
            lines: layout.lines,
            content_height,
            cursor,
            selections,
            blocks,
            ghost,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.read(cx);
        let focus_handle = input.focus_handle.clone();
        let origin = bounds.origin - input.scroll;
        if !input.multiline {
            dragging::follow(self.input.clone(), window);
        }
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let line_height = window.line_height();
        let lines = std::mem::take(&mut prepaint.lines);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in prepaint.blocks.drain(..) {
                window.paint_quad(quad);
            }
            for quad in prepaint.selections.drain(..) {
                window.paint_quad(quad);
            }
            for laid in &lines {
                let origin = origin + point(px(0.), laid.y);
                let _ =
                    laid.line
                        .paint(origin, line_height, gpui::TextAlign::Left, None, window, cx);
            }
            if let Some((ghost, at)) = prepaint.ghost.take() {
                let _ = ghost.paint(
                    origin + at,
                    line_height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        });
        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            // With the margin that [`caret_place`] may have put it in.
            let margin = point(px(CARET), px(0.));
            let bounds = Bounds::from_corners(bounds.origin - margin, bounds.bottom_right());
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(cursor);
            });
        }

        let height = prepaint.content_height;
        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(Layout {
                lines,
                line_height,
                height,
            });
            input.last_bounds = Some(bounds);
        });
    }
}
/// The input's ghost after its text, shaped, and where it goes: on the text's last row,
/// a little after its end, if it fits there. While the input is empty the ghost is its
/// placeholder instead ([`display`]).
fn ghost_after(
    input: &TextInput,
    layout: &Layout,
    width: Pixels,
    metrics: TextMetrics,
    window: &mut Window,
) -> Option<(gpui::ShapedLine, Point<Pixels>)> {
    let ghost = input.ghost.clone()?;
    if input.content.is_empty() || input.masked {
        return None;
    }
    let end = layout.position_for(input.shown(input.content.len()));
    let runs = runs_for(
        ghost.len(),
        window.text_style().font(),
        input.colors.placeholder,
        None,
    );
    let shaped = window
        .text_system()
        .shape_line(ghost, metrics.font_size, &runs, None);
    let x = end.x + px(GHOST_GAP);
    (x + shaped.width <= width).then_some((shaped, point(x, end.y)))
}

impl TextInput {
    /// `TextInput`, and `multiline`, `formatting` and `selected` when they apply.
    fn key_context(&self) -> gpui::KeyContext {
        let mut context = gpui::KeyContext::default();
        context.add("TextInput");
        if self.multiline {
            context.add("multiline");
        }
        if self.reports_start {
            context.add("reports_start");
        }
        if self.takes_tab {
            context.add("takes_tab");
        }
        // Only then: with nothing left to undo here, the key is the window's (a toast's Undo).
        if self.history.can_undo() {
            context.add("can_undo");
        }
        if self.history.can_redo() {
            context.add("can_redo");
        }
        if let Some(kind) = self.kind {
            context.add(kind);
        }
        if self.formatting.is_some() {
            context.add("formatting");
            // Only words can be formatted: with just spaces selected, ⌘K stays search.
            let words = self.content.get(self.selected_range.clone());
            if words.is_some_and(|w| !w.trim().is_empty()) {
                context.add("selected");
            }
        }
        context
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_theme(crate::appearance::is_dark(window, cx));
        let element = div()
            // An id makes the input its own node in the accessibility tree (see `a11y.rs`).
            .id("text-input")
            .flex()
            .key_context(self.key_context())
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::send_now))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::back_tab))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::format_bold))
            .on_action(cx.listener(Self::format_italic))
            .on_action(cx.listener(Self::format_code))
            .on_action(cx.listener(Self::format_link))
            .w_full()
            .child(TextElement { input: cx.entity() });
        self.accessible(element, window, cx)
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::accesskit::{ActionData, TextPosition, TextSelection};
    use gpui::{
        AccessibleAction, ClipboardString, ExternalPaths, ImageFormat, KeyBinding, TestAppContext,
    };

    struct Field14 {
        input: Entity<TextInput>,
    }

    impl Render for Field14 {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().text_size(px(14.)).child(
                div()
                    .debug_selector(|| "field".into())
                    .child(self.input.clone()),
            )
        }
    }

    #[gpui::test]
    fn a_multiline_field_is_one_line_of_its_own_text_tall(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let colors = InputColors {
            text: gpui::black(),
            placeholder: gpui::black(),
            cursor: gpui::black(),
            selection: gpui::black(),
        };
        let view = cx.new(|cx| Field14 {
            input: cx.new(|cx| TextInput::new("Message", colors, cx).multiline(5)),
        });
        cx.draw(
            point(px(0.), px(0.)),
            size(px(400.), px(300.)),
            move |_, _| view.into_any_element(),
        );

        let field = cx.debug_bounds("field").expect("the field was drawn");
        // 14 px text, GPUI's default line height (1.618), rounded: 23 px. Measuring with
        // the window's default 16 px text instead gave 26.
        assert_eq!(field.size.height, px(23.));
    }

    /// "Message #kitchen-and-garden" where there's little room beside it.
    #[gpui::test]
    fn a_message_boxs_hint_is_one_line_cut_with_dots(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let hint: SharedString = "Message #kitchen-and-garden".into();
        let cut = cx.update(|window, _| {
            assert_eq!(cut_to(hint.clone(), px(2000.), window), hint);
            cut_to(hint.clone(), px(120.), window)
        });
        assert!(cut.starts_with("Message") && cut.ends_with('…'), "{cut}");
        let rich = crate::shell::rich_colors(&crate::theme::Theme::load(false));
        let view = cx.new(|cx| Field14 {
            input: cx.new(|cx| (TextInput::new(hint, colors(), cx).multiline(5)).formatted(rich)),
        });
        cx.draw(
            point(px(0.), px(0.)),
            size(px(120.), px(300.)),
            move |_, _| view.into_any_element(),
        );
        let field = cx.debug_bounds("field").expect("the field was drawn");
        assert_eq!(field.size.height, px(23.), "one line");
    }

    /// "Find a page" beside "Ctrl+F" in a narrow window, where it ended in half a letter.
    #[gpui::test]
    fn a_one_line_fields_hint_is_cut_with_dots_too(cx: &mut TestAppContext) {
        let one_line = cx.new(|cx| TextInput::new("Find a page", colors(), cx));
        let several = cx.new(|cx| TextInput::new("What happened?", colors(), cx).multiline(5));
        cx.update(|cx| {
            assert!(is_short_hint(one_line.read(cx)));
            assert!(!is_short_hint(several.read(cx)), "there it goes on below");
            one_line.update(cx, |input, cx| input.set_text("Kettle", cx));
            assert!(!is_short_hint(one_line.read(cx)), "what you wrote scrolls");
        });
    }

    pub(super) fn colors() -> InputColors {
        InputColors {
            text: gpui::black(),
            placeholder: gpui::black(),
            cursor: gpui::black(),
            selection: gpui::black(),
        }
    }

    struct Host {
        input: Entity<TextInput>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.input.clone())
        }
    }

    /// A window showing one input made by `build`.
    pub(super) fn show(
        cx: &mut TestAppContext,
        build: impl FnOnce(&mut Context<TextInput>) -> TextInput + 'static,
    ) -> (Entity<TextInput>, &mut gpui::VisualTestContext) {
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            input: cx.new(build),
        });
        let input = host.read_with(cx, |h, _| h.input.clone());
        (input, cx)
    }

    /// The keys `input`'s owner hears about, as words, while `keys` are pressed in it.
    fn heard(
        input: &Entity<TextInput>,
        cx: &mut gpui::VisualTestContext,
        keys: &str,
    ) -> Vec<String> {
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let (a, b, c) = (heard.clone(), heard.clone(), heard.clone());
        let _subs = cx.update(|_, cx| {
            [
                cx.subscribe(input, move |_, key: &Navigate, _| {
                    a.borrow_mut().push(format!("{:?}", key.0))
                }),
                cx.subscribe(input, move |_, _: &Submit, _| {
                    b.borrow_mut().push("Submit".to_owned())
                }),
                cx.subscribe(input, move |_, _: &EmptyUp, _| {
                    c.borrow_mut().push("EmptyUp".to_owned())
                }),
            ]
        });
        cx.simulate_keystrokes(keys);
        heard.take()
    }

    #[gpui::test]
    fn backspace_at_the_start_goes_to_an_owner_that_asks(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx)
                .multiline(5)
                .with_text("2d6")
        });
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        let heard = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = heard.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&input, move |_, _: &BackspaceAtStart, _| {
                count.set(count.get() + 1)
            })
        });
        cx.simulate_keystrokes("home backspace");
        assert_eq!(heard.get(), 0, "not asked: only the bell");
        input.update(cx, |i, _| i.set_reports_start(true));
        cx.simulate_keystrokes("end backspace");
        assert_eq!(input.read_with(cx, |i, _| i.text().to_owned()), "2d");
        assert_eq!(heard.get(), 0, "not at the start");
        cx.simulate_keystrokes("home backspace");
        assert_eq!(heard.get(), 1);
        assert_eq!(
            input.read_with(cx, |i, _| i.text().to_owned()),
            "2d",
            "untouched"
        );
    }

    #[gpui::test]
    fn a_pair_goes_around_the_selection_or_the_caret(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx).with_text("say hi")
        });
        input.update(cx, |i, cx| {
            i.selected_range = 4..6;
            i.insert_pair("```\n", "\n```", cx);
        });
        input.read_with(cx, |i, _| {
            assert_eq!(i.text(), "say ```\nhi\n```");
            assert_eq!(i.cursor(), "say ```\nhi".len(), "after what was selected");
        });
        input.update(cx, |i, cx| {
            i.selected_range = 0..0;
            i.insert_pair("**", "**", cx);
        });
        input.read_with(cx, |i, _| {
            assert!(i.text().starts_with("****say"));
            assert_eq!(i.cursor(), 2, "between them");
        });
    }

    #[gpui::test]
    fn an_empty_input_shows_its_ghost_instead_of_its_placeholder(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| TextInput::new("Message", colors(), cx));
        input.read_with(cx, |i, _| assert_eq!(display(i).0, "Message"));
        input.update(cx, |i, cx| {
            i.set_ghost(Some("dice, such as 2d6".into()), cx)
        });
        input.read_with(cx, |i, _| assert_eq!(display(i).0, "dice, such as 2d6"));
        input.update(cx, |i, cx| i.set_text("2d", cx));
        input.read_with(cx, |i, _| {
            assert_eq!(display(i).0, "2d", "then after the text")
        });
        input.update(cx, |i, cx| {
            i.set_text("", cx);
            i.set_ghost(None, cx);
        });
        input.read_with(cx, |i, _| assert_eq!(display(i).0, "Message"));
    }

    pub(super) fn rich() -> RichColors {
        RichColors {
            text: gpui::black(),
            marker: gpui::black(),
            link: gpui::black(),
            code: gpui::black(),
            code_fill: gpui::red(),
            block_fill: gpui::blue(),
        }
    }

    gpui::actions!(text_input_test, [OuterK]);

    struct Outer {
        input: Entity<TextInput>,
        searched: usize,
    }

    impl Render for Outer {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("Outer")
                .on_action(cx.listener(|this, _: &OuterK, _, _| this.searched += 1))
                .size_full()
                .child(self.input.clone())
        }
    }

    #[gpui::test]
    fn the_format_keys_work_on_a_selection_and_leave_k_to_search_without_one(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            crate::keys::bind_keys(cx);
            cx.bind_keys([KeyBinding::new("cmd-k", OuterK, Some("Outer"))]);
        });
        let (outer, cx) = cx.add_window_view(|_, cx| Outer {
            input: cx.new(|cx| {
                TextInput::new("Message", colors(), cx)
                    .multiline(5)
                    .formatted(rich())
                    .with_text("make it big")
            }),
            searched: 0,
        });
        let input = outer.read_with(cx, |o, _| o.input.clone());
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));

        cx.simulate_keystrokes("cmd-k");
        assert_eq!(
            outer.read_with(cx, |o, _| o.searched),
            1,
            "nothing selected: search"
        );

        cx.simulate_keystrokes("shift-left shift-left shift-left cmd-b");
        input.read_with(cx, |i, _| {
            assert_eq!(i.text(), "make it **big**");
            assert_eq!(&i.text()[i.selection()], "big", "still selected");
        });
        cx.simulate_keystrokes("cmd-i");
        input.read_with(cx, |i, _| assert_eq!(i.text(), "make it ***big***"));
        cx.simulate_keystrokes("cmd-i cmd-b cmd-e");
        input.read_with(cx, |i, _| assert_eq!(i.text(), "make it `big`"));
        cx.simulate_keystrokes("cmd-e cmd-k");
        input.read_with(cx, |i, _| {
            assert_eq!(i.text(), "make it [big](https://)");
            assert_eq!(&i.text()[i.selection()], "https://", "the address, to type");
        });
        assert_eq!(
            outer.read_with(cx, |o, _| o.searched),
            1,
            "a selection: a link"
        );
    }

    /// A formatted multi-line input holding `text`, focused, its caret at the end.
    pub(super) fn message_input<'a>(
        cx: &'a mut TestAppContext,
        text: &'static str,
    ) -> (Entity<TextInput>, &'a mut gpui::VisualTestContext) {
        cx.update(crate::keys::bind_keys);
        let (input, cx) = show(cx, move |cx| {
            TextInput::new("Message", colors(), cx)
                .multiline(5)
                .formatted(rich())
                .with_text(text)
        });
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        (input, cx)
    }

    /// Whoever holds it needn't tell it, so none is forgotten: dark letters in a field that
    /// has turned dark can't be read.
    #[gpui::test]
    fn what_you_write_takes_the_new_theme(cx: &mut TestAppContext) {
        use yapp_client_core::Appearance;
        cx.update(|cx| crate::appearance::choose(Appearance::Light, cx));
        let theme = |dark| crate::theme::Theme::load(dark);
        let (input, cx) = show(cx, move |cx| {
            TextInput::new("Title", crate::shell::input_colors(&theme(false)), cx)
                .formatted(crate::shell::rich_colors(&theme(false)))
                .with_text("Hello")
        });
        for (choice, dark) in [(Appearance::Dark, true), (Appearance::Light, false)] {
            cx.update(|window, cx| {
                crate::appearance::choose(choice, cx);
                window.refresh();
            });
            cx.run_until_parked();
            let (text, rich) = input.read_with(cx, |i, _| i.drawn_in());
            assert_eq!(text, theme(dark).colors.text, "{choice:?}");
            assert!(
                rich == Some(crate::shell::rich_colors(&theme(dark))),
                "{choice:?}"
            );
        }
    }

    /// While it's written code has its fill, and a block its box, as in the message.
    #[gpui::test]
    fn code_has_its_fill_while_it_is_written(cx: &mut TestAppContext) {
        let (input, cx) = message_input(cx, "run `ls -l` now");
        let boxes = |cx: &mut gpui::VisualTestContext, color: Hsla| {
            cx.run_until_parked();
            let quads = cx.update(|window, _| window.painted_quads());
            let quads = quads.iter();
            let boxes = quads.filter(|quad| quad.background.as_solid() == Some(color));
            let mut boxes: Vec<_> = boxes.map(|quad| quad.bounds).collect();
            // One with round corners is drawn in several pieces.
            boxes.dedup();
            boxes.len()
        };
        assert_eq!(boxes(cx, rich().code_fill), 1);
        assert_eq!(boxes(cx, rich().block_fill), 0);
        input.update(cx, |i, cx| i.set_text("```\nls\n```", cx));
        assert_eq!(boxes(cx, rich().code_fill), 0);
        assert_eq!(boxes(cx, rich().block_fill), 1);
        input.update(cx, |i, cx| i.set_text("run ls", cx));
        assert_eq!(boxes(cx, rich().code_fill), 0);
    }

    #[gpui::test]
    fn the_code_key_makes_inline_code_on_a_line_and_a_block_over_lines(cx: &mut TestAppContext) {
        let (input, cx) = message_input(cx, "run ls now");
        cx.simulate_keystrokes("left left left left shift-left shift-left cmd-shift-c");
        input.read_with(cx, |i, _| assert_eq!(i.text(), "run `ls` now"));
        cx.simulate_keystrokes("cmd-shift-c");
        input.read_with(cx, |i, _| assert_eq!(i.text(), "run ls now", "off again"));

        input.update(cx, |i, cx| i.set_text("fn a()\nfn b()", cx));
        cx.simulate_keystrokes("cmd-a cmd-shift-c");
        input.read_with(cx, |i, _| {
            assert_eq!(i.text(), "```\nfn a()\nfn b()\n```");
            assert_eq!(&i.text()[i.selection()], "fn a()\nfn b()");
        });

        input.update(cx, |i, cx| i.set_text("look:", cx));
        cx.simulate_keystrokes("cmd-shift-c");
        input.read_with(cx, |i, _| {
            assert_eq!(
                i.text(),
                "look:\n```\n\n```",
                "nothing selected: a new block"
            );
            assert_eq!(i.selection(), 10..10, "the caret inside it");
        });
        // ⌘E, the old key, does the same with a selection.
        input.update(cx, |i, cx| i.set_text("run ls", cx));
        cx.simulate_keystrokes("shift-left shift-left cmd-e");
        input.read_with(cx, |i, _| assert_eq!(i.text(), "run `ls`"));
    }

    #[gpui::test]
    fn enter_in_a_code_block_starts_a_line_and_cmd_enter_sends(cx: &mut TestAppContext) {
        let (input, cx) = message_input(cx, "```");
        assert_eq!(heard(&input, cx, "enter"), Vec::<String>::new());
        input.read_with(cx, |i, _| assert_eq!(i.text(), "```\n"));
        cx.simulate_keystrokes("x");
        assert_eq!(heard(&input, cx, "enter"), Vec::<String>::new());
        assert_eq!(heard(&input, cx, "cmd-enter"), ["Submit"]);
        input.update(cx, |i, cx| i.set_text("```\nx\n```", cx));
        assert_eq!(heard(&input, cx, "enter"), ["Submit"], "after the block");
        input.update(cx, |i, cx| i.set_text("plain", cx));
        assert_eq!(heard(&input, cx, "enter"), ["Submit"]);
    }

    #[gpui::test]
    fn a_code_block_can_be_asked_for_by_name(cx: &mut TestAppContext) {
        let (input, cx) = message_input(cx, "say hi");
        cx.simulate_keystrokes("shift-left shift-left");
        input.update(cx, |i, cx| i.code_block(cx));
        input.read_with(cx, |i, _| assert_eq!(i.text(), "say \n```\nhi\n```"));
    }

    #[gpui::test]
    fn a_plain_input_doesnt_format(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Name", colors(), cx).with_text("big")
        });
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        cx.simulate_keystrokes("shift-left cmd-b");
        input.read_with(cx, |i, _| assert_eq!(i.text(), "big"));
    }

    #[gpui::test]
    fn with_a_list_open_the_arrows_and_enter_are_the_lists(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx)
                .multiline(5)
                .takes_tab()
                .with_text("hi @al")
        });
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        assert_eq!(heard(&input, cx, "tab enter"), ["Tab", "Submit"]);

        input.update(cx, |i, _| i.set_list_open(true));
        assert_eq!(
            heard(&input, cx, "up down home end tab enter"),
            ["Up", "Down", "Home", "End", "Tab", "Enter"],
            "nothing sent"
        );
        assert_eq!(input.read_with(cx, |i, _| i.text().to_owned()), "hi @al");

        input.update(cx, |i, _| i.set_list_open(false));
        assert_eq!(
            heard(&input, cx, "home"),
            Vec::<String>::new(),
            "the caret's again"
        );
        assert_eq!(input.read_with(cx, |i, _| i.cursor()), 0);
    }

    /// As an input method writes Japanese or Chinese: the word it's still making is marked, and
    /// the text it was accepted as takes its place.
    #[gpui::test]
    fn the_enter_that_accepts_a_composed_word_doesnt_send(cx: &mut TestAppContext) {
        let (input, cx) = message_input(cx, "");
        let making = |i: &mut TextInput, window: &mut Window, cx: &mut Context<TextInput>| {
            i.replace_and_mark_text_in_range(None, "にほんご", None, window, cx)
        };
        input.update_in(cx, making);
        for list_open in [false, true] {
            input.update(cx, |i, _| i.set_list_open(list_open));
            for keys in ["enter", "cmd-enter"] {
                assert_eq!(heard(&input, cx, keys), Vec::<String>::new(), "{keys}");
                input.read_with(cx, |i, _| assert_eq!(i.text(), "にほんご", "{keys}"));
            }
        }
        input.update(cx, |i, _| i.set_list_open(false));
        input.update_in(cx, |i, window, cx| {
            i.replace_text_in_range(None, "日本語", window, cx)
        });
        input.read_with(cx, |i, _| assert_eq!(i.text(), "日本語"));
        assert_eq!(heard(&input, cx, "enter"), ["Submit"], "the next one does");
    }

    #[gpui::test]
    fn up_in_an_empty_input_still_asks_to_edit_the_last_message(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx).multiline(5)
        });
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        assert_eq!(heard(&input, cx, "up"), ["EmptyUp"]);
    }

    fn act(
        input: &Entity<TextInput>,
        cx: &mut gpui::VisualTestContext,
        action: AccessibleAction,
        data: ActionData,
    ) {
        input.update_in(cx, |i, window, cx| {
            i.handle_accessible_action(action, Some(&data), window, cx)
        });
    }

    #[gpui::test]
    fn a_field_is_a_text_input_with_its_name_text_and_editing_actions(cx: &mut TestAppContext) {
        let (_, cx) = show(cx, |cx| {
            TextInput::new("Your name", colors(), cx).with_text("Ada")
        });

        let tree = crate::a11y_tree::tree(cx);
        let field = tree.one("TextInput");
        assert_eq!(
            field.label.as_deref(),
            Some("Your name"),
            "named by its placeholder"
        );
        assert_eq!(field.placeholder.as_deref(), Some("Your name"));
        assert_eq!(field.value.as_deref(), Some("Ada"));
        for action in [
            "Focus",
            "SetValue",
            "SetTextSelection",
            "ReplaceSelectedText",
        ] {
            assert!(field.accepts(action), "{action} in {:?}", field.actions);
        }
        let runs = tree.children_of(field);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].role, "TextRun");
        assert_eq!(runs[0].value.as_deref(), Some("Ada"));
    }

    #[gpui::test]
    fn a_label_names_the_field_instead_of_its_placeholder(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| {
            TextInput::new("At least 8 characters", colors(), cx)
        });
        input.update(cx, |i, cx| i.set_label("New password", cx));

        let tree = crate::a11y_tree::tree(cx);
        assert_eq!(tree.one("TextInput").label.as_deref(), Some("New password"));
    }

    #[gpui::test]
    fn a_multiline_field_describes_each_line(cx: &mut TestAppContext) {
        let (_, cx) = show(cx, |cx| {
            TextInput::new("Bio", colors(), cx)
                .multiline(4)
                .with_text("one\ntwo")
        });

        let tree = crate::a11y_tree::tree(cx);
        let field = tree.one("MultilineTextInput");
        assert_eq!(field.value.as_deref(), Some("one\ntwo"));
        let runs: Vec<_> = tree
            .children_of(field)
            .iter()
            .map(|r| r.value.clone().unwrap_or_default())
            .collect();
        assert_eq!(runs, ["one\n", "two"]);
    }

    #[gpui::test]
    fn a_password_field_never_tells_its_password(cx: &mut TestAppContext) {
        let (_, cx) = show(cx, |cx| {
            TextInput::new("Password", colors(), cx)
                .masked()
                .with_text("hunter2")
        });

        let tree = crate::a11y_tree::tree(cx);
        let field = tree.one("PasswordInput");
        assert_eq!(field.value.as_deref(), Some("•••••••"));
        assert!(
            tree.nodes
                .iter()
                .all(|n| !n.value.as_deref().unwrap_or("").contains("hunter2")),
            "{:#?}",
            tree.nodes
        );
    }

    #[gpui::test]
    fn the_focused_field_is_the_focused_node(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| TextInput::new("Message", colors(), cx));
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));

        let tree = crate::a11y_tree::tree(cx);
        assert_eq!(
            tree.focus.as_deref(),
            Some(tree.one("TextInput").key.as_str())
        );
    }

    #[gpui::test]
    fn setting_the_value_replaces_the_text_as_if_typed(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx).with_text("old")
        });
        act(
            &input,
            cx,
            AccessibleAction::SetValue,
            ActionData::Value("new text".into()),
        );

        input.read_with(cx, |i, _| {
            assert_eq!(i.text(), "new text");
            assert_eq!(i.cursor(), "new text".len(), "the caret goes to the end");
        });
    }

    #[gpui::test]
    fn a_single_line_field_set_to_several_lines_keeps_one(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| TextInput::new("Name", colors(), cx));
        act(
            &input,
            cx,
            AccessibleAction::SetValue,
            ActionData::Value("a\nb".into()),
        );

        input.read_with(cx, |i, _| assert_eq!(i.text(), "a b"));
    }

    #[gpui::test]
    fn replacing_the_selected_text_inserts_at_the_caret(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx).with_text("hi ")
        });
        act(
            &input,
            cx,
            AccessibleAction::ReplaceSelectedText,
            ActionData::Value("there".into()),
        );

        input.read_with(cx, |i, _| assert_eq!(i.text(), "hi there"));
    }

    #[gpui::test]
    fn a_screen_reader_can_select_text(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx).with_text("hello world")
        });
        crate::a11y_tree::tree(cx);
        let run = input.read_with(cx, |i, _| i.a11y_runs.borrow().clone());
        let at = |character_index| TextPosition {
            node: run[0],
            character_index,
        };
        // Selected backwards: from the end of "world" to its start.
        act(
            &input,
            cx,
            AccessibleAction::SetTextSelection,
            ActionData::SetTextSelection(TextSelection {
                anchor: at(11),
                focus: at(6),
            }),
        );

        input.read_with(cx, |i, _| {
            assert_eq!(i.selected_range, 6..11);
            assert!(i.selection_reversed);
            assert_eq!(i.cursor(), 6);
        });
    }

    #[gpui::test]
    fn a_screen_reader_doesnt_move_the_selection_mid_composition(cx: &mut TestAppContext) {
        let (input, cx) = show(cx, |cx| {
            TextInput::new("Message", colors(), cx).with_text("hello world")
        });
        crate::a11y_tree::tree(cx);
        let run = input.read_with(cx, |i, _| i.a11y_runs.borrow().clone());
        input.update(cx, |i, _| i.marked_range = Some(11..11));
        let before = input.read_with(cx, |i, _| i.selected_range.clone());
        act(
            &input,
            cx,
            AccessibleAction::SetTextSelection,
            ActionData::SetTextSelection(TextSelection {
                anchor: TextPosition {
                    node: run[0],
                    character_index: 0,
                },
                focus: TextPosition {
                    node: run[0],
                    character_index: 5,
                },
            }),
        );

        input.read_with(cx, |i, _| assert_eq!(i.selected_range, before));
    }

    #[gpui::test]
    fn an_address_pasted_over_words_makes_them_a_link(cx: &mut TestAppContext) {
        let (input, cx) = message_input(cx, "see this");
        let copied = |text: &str| ClipboardItem::new_string(text.into());
        let said = |i: &TextInput| (i.text().to_owned(), i.selection());
        let to = "https://a.example/x";
        cx.write_to_clipboard(copied(to));
        cx.simulate_keystrokes("shift-left shift-left shift-left shift-left cmd-v");
        let linked = format!("see [this]({to})");
        let end = linked.len();
        input.read_with(cx, |i, _| assert_eq!(said(i), (linked.clone(), end..end)));
        cx.simulate_keystrokes("cmd-z");
        input.read_with(cx, |i, _| assert_eq!(said(i), ("see this".into(), 4..8)));
        cx.simulate_keystrokes("cmd-z");
        input.read_with(cx, |i, _| assert_eq!(said(i), ("see this".into(), 4..8)));
        cx.simulate_keystrokes("cmd-shift-z");
        input.read_with(cx, |i, _| assert_eq!(i.text(), linked));

        // Nothing selected, or no address: as ever.
        cx.simulate_keystrokes("space cmd-v");
        input.read_with(cx, |i, _| assert_eq!(i.text(), format!("{linked} {to}")));
        cx.write_to_clipboard(copied("two words"));
        cx.simulate_keystrokes("cmd-a cmd-v");
        input.read_with(cx, |i, _| assert_eq!(i.text(), "two words"));

        // With a picture it isn't only an address.
        let mut item = copied(to);
        item.entries.push(ClipboardEntry::Image(png()));
        cx.write_to_clipboard(item);
        cx.simulate_keystrokes("cmd-a cmd-v");
        input.read_with(cx, |i, _| assert_eq!(i.text(), to));
    }

    #[gpui::test]
    fn an_address_is_only_pasted_where_nothing_is_formatted(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        for is_hidden in [false, true] {
            let (input, cx) = show(cx, move |cx| {
                let input = TextInput::new("Name", colors(), cx).with_text("this");
                if is_hidden { input.masked() } else { input }
            });
            cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
            cx.write_to_clipboard(ClipboardItem::new_string("https://a.example".into()));
            cx.simulate_keystrokes("cmd-a cmd-v");
            input.read_with(cx, |i, _| assert_eq!(i.text(), "https://a.example"));
        }
    }

    fn png() -> Image {
        Image {
            format: ImageFormat::Png,
            bytes: vec![1, 2, 3],
            id: 7,
        }
    }

    #[test]
    fn text_alone_is_not_a_file() {
        assert_eq!(
            pasted_files(&ClipboardItem::new_string("hi".into())),
            vec![]
        );
    }

    #[test]
    fn images_and_copied_files_are() {
        let item = ClipboardItem {
            entries: vec![
                ClipboardEntry::String(ClipboardString::new("https://example.com/cat.png".into())),
                ClipboardEntry::Image(png()),
                ClipboardEntry::ExternalPaths(ExternalPaths(
                    vec![PathBuf::from("/a.txt"), PathBuf::from("/b.pdf")].into(),
                )),
            ],
        };
        assert_eq!(
            pasted_files(&item),
            vec![
                PastedFile::Image(png()),
                PastedFile::Path("/a.txt".into()),
                PastedFile::Path("/b.pdf".into()),
            ]
        );
    }
}
