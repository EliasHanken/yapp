//! Text input with IME support: single-line, or multi-line with wrapping.
//!
//! Adapted from the `examples/input.rs` example of the `gpui` 0.3.0 crate
//! (Copyright Zed Industries, Inc., Apache-2.0). Changes from the example:
//! - optional multi-line mode ([`TextInput::multiline`]): text wraps to the width,
//!   Shift+Enter inserts a line break, Up/Down move between rows, pasted line breaks
//!   are kept, and the input grows up to a row limit and then scrolls to the cursor;
//! - Enter emits [`Submit`], Escape emits [`Cancel`], edits emit [`Changed`];
//! - colors come from the YAPP theme;
//! - a public API ([`TextInput::new`], [`TextInput::text`], [`TextInput::clear`]);
//! - the demo wrapper and its `main` are removed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, SharedString, Size, Style, TextRun, UTF16Selection,
    UnderlineStyle, Window, WrappedLine, actions, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::*;

use crate::text_model::{line_for_offset, line_starts, normalize_pasted, reveal};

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
        Escape,
        Newline,
        Up,
        Down,
        SelectUp,
        SelectDown,
    ]
);

/// Enter was pressed (not while composing with an IME).
pub struct Submit;
/// Escape was pressed.
pub struct Cancel;
/// The text changed.
pub struct Changed;

/// Colors the input paints with.
#[derive(Clone, Copy)]
pub struct InputColors {
    pub text: Hsla,
    pub placeholder: Hsla,
    pub cursor: Hsla,
    pub selection: Hsla,
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        KeyBinding::new("cmd-a", SelectAll, Some("TextInput")),
        KeyBinding::new("cmd-v", Paste, Some("TextInput")),
        KeyBinding::new("cmd-c", Copy, Some("TextInput")),
        KeyBinding::new("cmd-x", Cut, Some("TextInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("TextInput")),
        KeyBinding::new("ctrl-v", Paste, Some("TextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("TextInput")),
        KeyBinding::new("ctrl-x", Cut, Some("TextInput")),
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
        KeyBinding::new("enter", Enter, Some("TextInput")),
        KeyBinding::new("escape", Escape, Some("TextInput")),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, Some("TextInput")),
        // Multi-line only, so single-line inputs inside other contexts (the search overlay
        // uses Up/Down for its results) keep their parents' bindings.
        KeyBinding::new("shift-enter", Newline, Some(MULTILINE)),
        KeyBinding::new("up", Up, Some(MULTILINE)),
        KeyBinding::new("down", Down, Some(MULTILINE)),
        KeyBinding::new("shift-up", SelectUp, Some(MULTILINE)),
        KeyBinding::new("shift-down", SelectDown, Some(MULTILINE)),
    ]);
}

const MULTILINE: &str = "TextInput && multiline";

/// One hard line as laid out in the last frame.
struct LaidLine {
    /// Byte offset of the line's first character in the content.
    start: usize,
    /// Top of the line in content coordinates (before scrolling).
    y: Pixels,
    line: WrappedLine,
}

/// The last frame's layout: what mouse, IME and Up/Down queries are answered from.
struct Layout {
    lines: Vec<LaidLine>,
    line_height: Pixels,
    height: Pixels,
}

impl Layout {
    /// Content-coordinate position of the top-left of the row holding `offset`.
    fn position_for(&self, offset: usize) -> Point<Pixels> {
        let starts: Vec<usize> = self.lines.iter().map(|l| l.start).collect();
        let Some(laid) = self.lines.get(line_for_offset(&starts, offset)) else {
            return point(px(0.), px(0.));
        };
        let local = offset.saturating_sub(laid.start).min(laid.line.len());
        let p = laid
            .line
            .position_for_index(local, self.line_height)
            .unwrap_or_default();
        point(p.x, laid.y + p.y)
    }

    /// The offset closest to a content-coordinate point.
    fn index_for(&self, p: Point<Pixels>) -> usize {
        let Some(laid) = self
            .lines
            .iter()
            .rev()
            .find(|l| l.y <= p.y)
            .or(self.lines.first())
        else {
            return 0;
        };
        let local_y =
            (p.y - laid.y).clamp(px(0.), laid.line.size(self.line_height).height - px(1.));
        let local = match laid
            .line
            .closest_index_for_position(point(p.x.max(px(0.)), local_y), self.line_height)
        {
            Ok(i) | Err(i) => i,
        };
        laid.start + local.min(laid.line.len())
    }
}

impl EventEmitter<Submit> for TextInput {}
impl EventEmitter<Cancel> for TextInput {}
impl EventEmitter<Changed> for TextInput {}

pub struct TextInput {
    colors: InputColors,
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<Layout>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    multiline: bool,
    max_rows: usize,
    scroll_y: Pixels,
}

impl TextInput {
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
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    /// Home/End go to the start/end of the current hard line (the whole text when
    /// single-line).
    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let starts = line_starts(&self.content);
        let line = line_for_offset(&starts, self.cursor_offset());
        self.move_to(starts[line], window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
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
        let p = layout.position_for(self.cursor_offset());
        let y = p.y + layout.line_height * (rows + 0.5);
        if y < px(0.) {
            0
        } else if y >= layout.height {
            self.content.len()
        } else {
            layout.index_for(point(p.x, y))
        }
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical_target(-1.), window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical_target(1.), window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical_target(-1.), window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical_target(1.), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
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
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = normalize_pasted(&text, self.multiline);
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }

        let (Some(bounds), Some(layout)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() && self.scroll_y <= px(0.) {
            return 0;
        }
        if position.y > bounds.bottom()
            && bounds.top() + layout.height - self.scroll_y <= bounds.bottom()
        {
            return self.content.len();
        }
        layout.index_for(self.to_content(position, bounds))
    }

    /// Window coordinates to content coordinates (scrolling applied).
    fn to_content(&self, p: Point<Pixels>, bounds: &Bounds<Pixels>) -> Point<Pixels> {
        point(p.x - bounds.left(), p.y - bounds.top() + self.scroll_y)
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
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
        self.content = "".into();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_layout = None;
        self.last_bounds = None;
        self.is_selecting = false;
        self.scroll_y = px(0.);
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
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            multiline: false,
            max_rows: 1,
            scroll_y: px(0.),
        }
    }

    /// Multi-line mode: wraps, keeps line breaks, grows up to `max_rows` rows, then scrolls.
    pub fn multiline(mut self, max_rows: usize) -> Self {
        self.multiline = true;
        self.max_rows = max_rows.max(1);
        self
    }

    pub fn text(&self) -> &str {
        &self.content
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

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.is_none() {
            cx.emit(Submit);
        }
    }

    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(Cancel);
    }
}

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
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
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
        self.marked_range = None;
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
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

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
        let origin = point(bounds.left(), bounds.top() - self.scroll_y);
        let start = layout.position_for(range.start);
        let end = layout.position_for(range.end);
        // A range spanning rows is reported as its first row: enough for the IME's
        // candidate window, which is what asks.
        let end_x = if end.y == start.y {
            end.x
        } else {
            bounds.size.width
        };
        Some(Bounds::from_corners(
            origin + start,
            origin + point(end_x, start.y + layout.line_height),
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
        let utf8_index = layout.index_for(self.to_content(point, &bounds));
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
}

/// Text runs for `len` bytes, underlining the IME's marked range.
fn runs_for(len: usize, font: Font, color: Hsla, marked: Option<&Range<usize>>) -> Vec<TextRun> {
    let run = TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let Some(marked) = marked else {
        return vec![run];
    };
    vec![
        TextRun {
            len: marked.start,
            ..run.clone()
        },
        TextRun {
            len: marked.end - marked.start,
            underline: Some(UnderlineStyle {
                color: Some(run.color),
                thickness: px(1.0),
                wavy: false,
            }),
            ..run.clone()
        },
        TextRun {
            len: len - marked.end,
            ..run
        },
    ]
    .into_iter()
    .filter(|run| run.len > 0)
    .collect()
}

/// What the input displays: its text, or the placeholder when empty.
fn display(input: &TextInput) -> (SharedString, Hsla) {
    if input.content.is_empty() {
        (input.placeholder.clone(), input.colors.placeholder)
    } else {
        (input.content.clone(), input.colors.text)
    }
}

/// Shapes `text` wrapped to `width` (no wrapping when single-line) and stacks the lines.
fn lay_out(
    text: SharedString,
    runs: &[TextRun],
    width: Option<Pixels>,
    window: &mut Window,
) -> (Vec<LaidLine>, Pixels) {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let line_height = window.line_height();
    let starts = line_starts(&text);
    let shaped = window
        .text_system()
        .shape_text(text, font_size, runs, width, None)
        .unwrap_or_default();
    let mut y = px(0.);
    let mut lines = Vec::with_capacity(shaped.len());
    for (line, start) in shaped.into_iter().zip(starts) {
        let height = line.size(line_height).height;
        lines.push(LaidLine { start, y, line });
        y += height;
    }
    (lines, y.max(line_height))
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
        // Height follows the wrapped text, up to `max_rows` rows.
        let (text, color) = display(input);
        let runs = runs_for(text.len(), window.text_style().font(), color, None);
        let max_rows = input.max_rows;
        let layout_id =
            window.request_measured_layout(style, move |known, available, window, _cx| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let (_, height) = lay_out(text.clone(), &runs, width, window);
                let line_height = window.line_height();
                Size {
                    width: width.unwrap_or_default(),
                    height: height.min(line_height * max_rows),
                }
            });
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
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let multiline = input.multiline;
        let (text, color) = display(input);
        let runs = runs_for(
            text.len(),
            window.text_style().font(),
            color,
            input.marked_range.as_ref(),
        );
        let wrap = multiline.then_some(bounds.size.width);
        let (lines, content_height) = lay_out(text, &runs, wrap, window);
        let line_height = window.line_height();
        let layout = Layout {
            lines,
            line_height,
            height: content_height,
        };

        // Keep the cursor in view when the text is taller than the input.
        let cursor_pos = layout.position_for(cursor);
        let scroll = reveal(
            f32::from(input.scroll_y),
            f32::from(cursor_pos.y),
            f32::from(cursor_pos.y + line_height),
            f32::from(bounds.size.height),
        );
        let scroll = px(scroll.min(f32::from((content_height - bounds.size.height).max(px(0.)))));
        self.input.update(cx, |input, _| input.scroll_y = scroll);
        let origin = point(bounds.left(), bounds.top() - scroll);

        let (selections, cursor) = if selected_range.is_empty() {
            let quad = fill(
                Bounds::new(origin + cursor_pos, size(px(2.), line_height)),
                colors.cursor,
            );
            (Vec::new(), Some(quad))
        } else {
            let start = layout.position_for(selected_range.start);
            let end = layout.position_for(selected_range.end);
            let mut quads = Vec::new();
            let mut row_y = start.y;
            while row_y <= end.y {
                let left = if row_y == start.y { start.x } else { px(0.) };
                let right = if row_y == end.y {
                    end.x
                } else {
                    bounds.size.width
                };
                if right > left {
                    quads.push(fill(
                        Bounds::from_corners(
                            origin + point(left, row_y),
                            origin + point(right, row_y + line_height),
                        ),
                        colors.selection,
                    ));
                }
                row_y += line_height;
            }
            (quads, None)
        };
        PrepaintState {
            lines: layout.lines,
            content_height,
            cursor,
            selections,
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
        let scroll = input.scroll_y;
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let line_height = window.line_height();
        let lines = std::mem::take(&mut prepaint.lines);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in prepaint.selections.drain(..) {
                window.paint_quad(quad);
            }
            for laid in &lines {
                let origin = point(bounds.left(), bounds.top() + laid.y - scroll);
                let _ =
                    laid.line
                        .paint(origin, line_height, gpui::TextAlign::Left, None, window, cx);
            }
            if focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });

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
impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .key_context(if self.multiline {
                "TextInput multiline"
            } else {
                "TextInput"
            })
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
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .w_full()
            .child(TextElement { input: cx.entity() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
