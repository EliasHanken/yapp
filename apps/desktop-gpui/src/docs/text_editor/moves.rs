//! Moving in a page: the caret and the selection, with the keys and the mouse.

use std::ops::Range;
use std::time::Duration;

use gpui::{
    Context, DispatchPhase, Div, Entity, InteractiveElement as _, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Stateful, Window, actions, point, px,
};

use super::text::Place;
use super::{PressedOn, TextEditor};
use yapp_client_core::composer::ListKey;

use crate::text_input::history::How;
use crate::text_input::{
    Backspace, Delete, Down, End, Home, Left, Right, SelectDown, SelectLeft, SelectRight, SelectUp,
    Up,
};
use crate::text_model::word_range;

actions!(
    page_text,
    [
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordBack,
        DeleteWordAhead,
        SelectToRowStart,
        SelectToRowEnd,
        ToStart,
        ToEnd,
        SelectToStart,
        SelectToEnd,
        ScreenUp,
        ScreenDown,
        SelectScreenUp,
        SelectScreenDown,
        FormatStrike,
    ]
);

/// How often a drag held past the page's edge goes on, by a row.
const GOES_ON: Duration = Duration::from_millis(50);

/// On a Mac a step by word goes to the end of a word, elsewhere to the start of the next.
const WORD_ENDS: bool = cfg!(target_os = "macos");

/// Where a move goes.
#[derive(Clone, Copy)]
enum To {
    Left,
    Right,
    WordLeft,
    WordRight,
    RowStart,
    RowEnd,
    Up,
    Down,
    ScreenUp,
    ScreenDown,
    Start,
    End,
}

/// `element` hears the keys that move, and those that delete.
pub(super) fn listen(element: Stateful<Div>, cx: &mut Context<TextEditor>) -> Stateful<Div> {
    macro_rules! moves {
        ($element:expr, $($action:ident => $to:ident, $selects:literal;)*) => {
            $element$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                this.go(To::$to, $selects, window, cx)
            })))*
        };
    }
    moves!(element,
        Left => Left, false;
        SelectLeft => Left, true;
        Right => Right, false;
        SelectRight => Right, true;
        WordLeft => WordLeft, false;
        SelectWordLeft => WordLeft, true;
        WordRight => WordRight, false;
        SelectWordRight => WordRight, true;
        Home => RowStart, false;
        SelectToRowStart => RowStart, true;
        End => RowEnd, false;
        SelectToRowEnd => RowEnd, true;
        Up => Up, false;
        SelectUp => Up, true;
        Down => Down, false;
        SelectDown => Down, true;
        ScreenUp => ScreenUp, false;
        SelectScreenUp => ScreenUp, true;
        ScreenDown => ScreenDown, false;
        SelectScreenDown => ScreenDown, true;
        ToStart => Start, false;
        SelectToStart => Start, true;
        ToEnd => End, false;
        SelectToEnd => End, true;
    )
    .on_action(cx.listener(|this, _: &Backspace, window, cx| this.delete(To::Left, window, cx)))
    .on_action(cx.listener(|this, _: &Delete, window, cx| this.delete(To::Right, window, cx)))
    .on_action(
        cx.listener(|this, _: &DeleteWordBack, window, cx| this.delete(To::WordLeft, window, cx)),
    )
    .on_action(
        cx.listener(|this, _: &DeleteWordAhead, window, cx| this.delete(To::WordRight, window, cx)),
    )
}

impl TextEditor {
    /// Put the caret at `place`, or select up to it. The view follows.
    pub(super) fn select(&mut self, place: Place, selects: bool, cx: &mut Context<Self>) {
        let place = self.text.within(place);
        self.selection.caret = place;
        if !selects {
            self.selection.anchor = place;
        }
        (self.ends_row, self.along, self.reveal) = (false, None, true);
        self.joiner = None;
        self.history.close();
        cx.notify();
    }

    pub(in super::super) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.select(Place::default(), false, cx);
        self.select(self.text.end(), true, cx);
        // Nobody asked to see the end.
        self.reveal = false;
    }

    fn go(&mut self, to: To, selects: bool, window: &mut Window, cx: &mut Context<Self>) {
        let for_list = match to {
            To::Up => Some(ListKey::Up),
            To::Down => Some(ListKey::Down),
            To::RowStart => Some(ListKey::Home),
            To::RowEnd => Some(ListKey::End),
            _ => None,
        };
        if let Some(key) = for_list.filter(|_| !selects)
            && self.send_to_list(key, cx)
        {
            return;
        }
        let selected = self.selection.range();
        let caret = self.selection.caret;
        // An arrow leaves a selection by its own side.
        if !selects && !selected.is_empty() {
            match to {
                To::Left => return self.moved(selected.start, false, window, cx),
                To::Right => return self.moved(selected.end, false, window, cx),
                _ => {}
            }
        }
        match to {
            To::Up | To::Down | To::ScreenUp | To::ScreenDown => {
                self.go_by_rows(to, selects, window, cx)
            }
            To::RowStart | To::RowEnd => {
                let Some(shaped) = self.shape_now(caret.paragraph, window) else {
                    return;
                };
                let row = shaped.row_range(shaped.row_of(caret.byte, self.ends_row));
                let end = matches!(to, To::RowEnd);
                let byte = if end { row.end } else { row.start };
                let ends_row = end && byte < shaped.line.len();
                self.moved(Place::new(caret.paragraph, byte), selects, window, cx);
                self.ends_row = ends_row;
            }
            _ => {
                let place = self.beside(caret, to);
                self.moved(place, selects, window, cx)
            }
        }
    }

    /// Where a step from `place` that needs no rows goes.
    fn beside(&self, place: Place, to: To) -> Place {
        match to {
            To::Left => self.text.before(place),
            To::Right => self.text.after(place),
            To::WordLeft => self.text.word_before(place),
            To::WordRight => self.text.word_after(place, WORD_ENDS),
            To::Start => Place::default(),
            To::End => self.text.end(),
            _ => place,
        }
    }

    fn moved(&mut self, to: Place, selects: bool, window: &Window, cx: &mut Context<Self>) {
        self.select(to, selects, cx);
        window.notify_text_selection_changed(&self.focus_handle);
    }

    /// Up or down by a row, or by as many as are in view: always as far right as where it
    /// began, over shorter rows too. Past the first row is the start, past the last the end.
    fn go_by_rows(&mut self, to: To, selects: bool, window: &mut Window, cx: &mut Context<Self>) {
        let down = matches!(to, To::Down | To::ScreenDown);
        let screen = matches!(to, To::ScreenUp | To::ScreenDown);
        let mut at = self.selection.caret;
        let Some(mut shaped) = self.shape_now(at.paragraph, window) else {
            return;
        };
        let mut row = shaped.row_of(at.byte, self.ends_row);
        let x = self.along.unwrap_or_else(|| shaped.x(at.byte, row));
        let began = self.top(at.paragraph) + shaped.row * row;
        // A row of the screen before stays in sight.
        let mut left = match screen {
            true => self.scroll.bounds().size.height - shaped.row * 2.,
            false => px(0.),
        };
        let mut ends_row = false;
        loop {
            let last = match down {
                true => row + 1 == shaped.rows.len(),
                false => row == 0,
            };
            if !last {
                row = if down { row + 1 } else { row - 1 };
            } else {
                let next = match down {
                    true => at.paragraph + 1,
                    false => at.paragraph.wrapping_sub(1),
                };
                let Some(over) = (next < self.text.paragraphs().len())
                    .then(|| self.shape_now(next, window))
                    .flatten()
                else {
                    at = if down {
                        self.text.end()
                    } else {
                        Place::default()
                    };
                    break;
                };
                shaped = over;
                at.paragraph = next;
                row = if down { 0 } else { shaped.rows.len() - 1 };
            }
            let there = point(x, shaped.row * (row as f32 + 0.5));
            (at.byte, ends_row) = shaped.nearest(there);
            left -= shaped.row;
            if left <= px(0.) {
                break;
            }
        }
        self.moved(at, selects, window, cx);
        (self.ends_row, self.along) = (ends_row, Some(x));
        if screen {
            let row = self.shape_now(at.paragraph, window);
            let row = row.map_or(px(0.), |s| s.caret(at.byte, ends_row).y);
            let went = self.top(at.paragraph) + row - began;
            let offset = self.scroll.offset();
            let furthest = -self.scroll.max_offset().y.abs();
            let y = (offset.y - went).max(furthest).min(px(0.));
            self.scroll.set_offset(point(offset.x, y));
            if let Some(held) = &mut self.held {
                held.offset = y;
            }
        }
    }

    fn delete(&mut self, to: To, window: &mut Window, cx: &mut Context<Self>) {
        let mut range = self.replaced();
        let mut how = How::Keys;
        if range.is_empty() {
            let caret = self.selection.caret;
            let there = self.beside(caret, to);
            range = caret.min(there)..caret.max(there);
            if matches!(to, To::WordLeft | To::WordRight) {
                how = How::AtOnce;
            }
        }
        if !range.is_empty() {
            self.type_over(range, "", how, window, cx);
        }
    }

    /// The place at `position` in the window, and whether that's the end of a row that wraps.
    pub(super) fn place_at(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
    ) -> (Place, bool) {
        let Some(top) = self.seen.as_ref().map(|s| s.bounds.origin) else {
            return Default::default();
        };
        let at = position - top;
        if at.y < px(0.) {
            return Default::default();
        }
        let (ix, y) = self.paragraph_at(at.y);
        let Some(shaped) = self.shape_now(ix, window) else {
            return Default::default();
        };
        if at.y >= y + shaped.height() && ix + 1 == self.text.paragraphs().len() {
            return (self.text.end(), false);
        }
        let (byte, ends_row) = shaped.nearest(point(at.x, at.y - y));
        (Place::new(ix, byte), ends_row)
    }

    /// The word, or whatever character, at `position`.
    fn word_at(&mut self, position: Point<Pixels>, window: &mut Window) -> Range<Place> {
        let (place, _) = self.place_at(position, window);
        let ix = place.paragraph;
        let left = (self.seen.as_ref()).map_or(px(0.), |s| s.bounds.left());
        let top = (self.seen.as_ref()).map_or(px(0.), |s| s.bounds.top()) + self.top(ix);
        let Some(shaped) = self.shape_now(ix, window) else {
            return place..place;
        };
        let byte = shaped.character_at(position - point(left, top));
        let word = word_range(self.text.line(ix), byte);
        Place::new(ix, word.start)..Place::new(ix, word.end)
    }

    pub(super) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.request_virtual_keyboard();
        let (place, ends_row) = self.place_at(event.position, window);
        let shift = event.modifiers.shift;
        self.on_name = None;
        if event.click_count == 1 && !shift && !self.is_composing() {
            self.name_pressed(event.position);
        }
        if let Some(id) = self.noted_at(place).filter(|_| !shift) {
            cx.emit(PressedOn(id));
        }
        let pressed = match event.click_count {
            2 if !shift => self.word_at(event.position, window),
            // A third press takes the paragraph.
            n if n > 2 && !shift => {
                let end = self.text.line(place.paragraph).len();
                Place::new(place.paragraph, 0)..Place::new(place.paragraph, end)
            }
            _ => place..place,
        };
        if pressed.is_empty() {
            self.moved(place, shift, window, cx);
            self.ends_row = ends_row;
        } else {
            self.moved(pressed.start, false, window, cx);
            self.moved(pressed.end, true, window, cx);
        }
        self.pressed = Some(match shift {
            true => self.selection.anchor..self.selection.anchor,
            false => pressed,
        });
        // It's in view already.
        self.reveal = false;
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.pressed.is_some()
    }

    pub(super) fn stop_dragging(&mut self) {
        (self.pressed, self.drags_on, self.on_name) = (None, None, None);
    }

    /// The pointer is at `position` with the button down: what's between there and where it
    /// went down is selected, after a double-click in whole words.
    fn drag_to(
        &mut self,
        position: Point<Pixels>,
        beyond: i8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pressed) = self.pressed.clone() else {
            return;
        };
        let mut position = position;
        if let Some(seen) = self.seen.as_ref().filter(|_| beyond != 0) {
            position.y = match beyond < 0 {
                true => seen.view.top() + px(1.),
                false => seen.view.bottom() - px(1.),
            };
        }
        // Past the edge: first as far as is in view.
        let edge = self.place_at(position, window).0;
        let caret = self.selection.caret;
        if beyond < 0 && caret <= edge || beyond > 0 && caret >= edge {
            // Then a row further, which brings it there.
            let to = if beyond < 0 { To::Up } else { To::Down };
            let along = position.x - self.seen.as_ref().map_or(px(0.), |s| s.bounds.left());
            self.along = Some(along.max(px(0.)));
            return self.go_by_rows(to, true, window, cx);
        }
        let (at, ends_row) = self.place_at(position, window);
        let (anchor, caret) = match pressed.is_empty() {
            true => (pressed.start, at),
            false => {
                let word = self.word_at(position, window);
                match at < pressed.start {
                    true => (pressed.end, word.start.min(at)),
                    false => (pressed.start, word.end.max(pressed.end)),
                }
            }
        };
        if (self.selection.anchor, self.selection.caret) != (anchor, caret) {
            self.on_name = None;
            self.selection.anchor = anchor;
            self.moved(caret, true, window, cx);
            self.ends_row = ends_row && caret == at;
            self.reveal = beyond != 0;
        }
    }

    fn dragged(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The button came up where nobody told us.
        if !event.dragging() {
            return self.stop_dragging();
        }
        let position = event.position;
        let beyond = self.seen.as_ref().map_or(0, |seen| {
            i8::from(position.y > seen.view.bottom()) - i8::from(position.y < seen.view.top())
        });
        self.drag_to(position, beyond, window, cx);
        self.drags_on = (beyond != 0).then(|| {
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(GOES_ON).await;
                    let went = this.update_in(cx, |this, window, cx| {
                        this.drag_to(position, beyond, window, cx)
                    });
                    if went.is_err() {
                        return;
                    }
                }
            })
        });
    }
}

/// Hear the pointer wherever it is in the window while `editor` is dragged in. While painting.
pub(super) fn follow_drag(editor: &Entity<TextEditor>, window: &mut Window) {
    let moving = editor.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture && moving.read(cx).is_dragging() {
            moving.update(cx, |editor, cx| editor.dragged(event, window, cx));
        }
    });
    let editor = editor.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && editor.read(cx).is_dragging() {
            editor.update(cx, |editor, cx| {
                editor.name_let_go(event.position, cx);
                editor.stop_dragging();
            });
        }
    });
}
