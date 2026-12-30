//! Formatting what's written, and what else is changed in several places at once: all of it is
//! one edit and one step to undo, and moves nobody's cursor but where something is put in.
//! What goes and comes is worked out in [`marks`](super::super::marks).

use std::ops::Range;

use gpui::{Context, Focusable as _, Pixels, Point, Window, point, px};
use yapp_domain::{DocEdit, DocEditPart};

use super::super::marks::{self, Markup, Rewrite};
use super::super::under::Under;
use super::TextEditor;
use super::text::{Count, Place};
use crate::text_input::history::How;
use crate::text_model::difference;

impl TextEditor {
    /// Put `what` on what's selected, or take it off if all of it has it.
    pub(crate) fn mark(&mut self, what: Markup, cx: &mut Context<Self>) {
        if let Some(made) = marks::switch(&self.text(), self.selection(), what) {
            self.rewrite(made, cx);
        }
    }

    /// Make `made`, which was worked out for the text as it is now. Not while an input method
    /// composes, as with everything that's put in.
    pub(crate) fn rewrite(&mut self, made: Rewrite, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let place = |at| self.text.place(Count::Bytes, at);
        let chars = |at| self.text.count(Count::Chars, place(at));
        let parts = made.parts.iter().map(|(range, new)| DocEditPart {
            at: chars(range.start),
            removed: chars(range.end) - chars(range.start),
            text: new.clone(),
        });
        let Ok(edit) = DocEdit::try_from(parts.collect::<Vec<_>>()) else {
            // More places than one edit may have: what's between them goes along.
            let old = self.text();
            if let Ok(new) = applied(&old, &made) {
                let (range, added) = difference(&old, &new);
                let range = place(range.start)..place(range.end);
                self.write(range, added, Some(made.selected), How::AtOnce, cx);
            }
            return;
        };
        if !self.is_taken(&edit) {
            return cx.emit(super::NotTaken);
        }
        let before = self.selected();
        let back = self.make(&edit);
        let place = |at| self.text.place(Count::Bytes, at);
        self.selection = super::Selection {
            anchor: place(made.selected.start),
            caret: place(made.selected.end),
        };
        let after = self.selected();
        self.history.record_edit(back, before, after);
        self.wrote(edit, cx);
    }

    /// The right button went down at `position`. The keys go there, and the caret, unless it's
    /// in what's selected. What's there, or `None` over the text.
    pub(crate) fn pressed_right(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Under> {
        let seen = self.seen.as_ref()?;
        let top = seen.bounds.top();
        let is_here = seen.view.contains(&position) && position.y >= top;
        if !is_here {
            return None;
        }
        window.focus(&self.focus_handle(cx), cx);
        let (place, _) = self.place_at(position, window);
        let selected = self.selection.range();
        let in_selected = selected.start <= place && place <= selected.end;
        if self.selection.is_empty() || !in_selected {
            self.select(place, false, cx);
            // It's in view already.
            self.reveal = false;
        }
        let (letter, on_it) = self.letter_at(position, place.paragraph, window);
        let at = self.text.count(Count::Bytes, letter);
        Some(Under::in_text(&self.text(), at, on_it))
    }

    /// The letter at `position` in paragraph `ix`, and whether it's on it and not only beside.
    fn letter_at(&mut self, at: Point<Pixels>, ix: usize, window: &mut Window) -> (Place, bool) {
        let start = Place::new(ix, 0);
        let Some(top) = self.seen.as_ref().map(|s| s.bounds.origin) else {
            return (start, false);
        };
        let at = at - top - point(px(0.), self.top(ix));
        let Some(shaped) = self.shape_now(ix, window) else {
            return (start, false);
        };
        let byte = shaped.character_at(at);
        let row = shaped.row_of(byte, false);
        let right = shaped.x(shaped.row_range(row).end, row);
        let on_it = at.x <= right && at.y <= shaped.height();
        (Place::new(ix, byte), on_it)
    }

    /// What's where the caret is, and the place under it in the window: for the menu by key.
    pub(crate) fn at_caret(&mut self, window: &mut Window) -> Option<(Under, Point<Pixels>)> {
        let caret = self.selection.caret;
        let shaped = self.shape_now(caret.paragraph, window)?;
        let seen = self.seen.as_ref()?;
        let from = seen.bounds.origin + point(px(0.), self.top(caret.paragraph));
        let mut under = from + shaped.caret(caret.byte, self.ends_row);
        under.y += shaped.row;
        // It may be scrolled out of sight.
        under.y = under.y.min(seen.view.bottom()).max(seen.view.top());
        let at = self.text.count(Count::Bytes, caret);
        Some((Under::in_text(&self.text(), at, true), under))
    }

    /// Put the caret at the byte `at`, in view.
    pub(crate) fn go_to_byte(&mut self, at: usize, cx: &mut Context<Self>) {
        self.select(self.text.place(Count::Bytes, at), false, cx);
    }

    /// Where that letter is in the window.
    #[cfg(test)]
    pub(crate) fn point_for_tests(
        &mut self,
        paragraph: usize,
        byte: usize,
        window: &mut Window,
    ) -> Point<Pixels> {
        let shaped = self.shape_now(paragraph, window).expect("it's there");
        let at = shaped.caret(byte, false) + point(px(1.), shaped.row / 2.);
        let origin = self.seen.as_ref().expect("drawn").bounds.origin;
        origin + at + point(px(0.), self.top(paragraph))
    }
}

/// `text` after `made`.
fn applied(text: &str, made: &Rewrite) -> Result<String, ()> {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, new) in &made.parts {
        let Range { start, end } = *range;
        out.push_str(text.get(at..start).ok_or(())?);
        out.push_str(new);
        at = end;
    }
    out.push_str(text.get(at..).ok_or(())?);
    Ok(out)
}
