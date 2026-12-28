//! What the system's input methods and assistive technology ask of a page, and tell it. The
//! system counts in UTF-16 units from the start of the page.

use std::ops::Range;

use gpui::accesskit::{ActionData, Role};
use gpui::{
    AccessibleAction, Bounds, Context, Div, EntityInputHandler, Pixels, Point, Stateful,
    StatefulInteractiveElement as _, UTF16Selection, Window, point,
};

use super::TextEditor;
use super::text::{Count, Place};
use crate::text_input::a11y::AccessibleText;
use crate::text_input::history::How;
use crate::text_model::normalize_pasted;

/// Hidden until what comes after it is there: what joins two emoji or keeps two letters apart,
/// and the letters in a flag but its last. A system may type an emoji one of these at a time.
fn waits_for_more(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}' | '\u{E0020}'..='\u{E007E}')
}

impl TextEditor {
    fn places_at(&self, range: &Range<usize>) -> Range<Place> {
        let start = self.text.place(Count::Utf16, range.start);
        start..self.text.place(Count::Utf16, range.end).max(start)
    }

    fn to_utf16(&self, range: &Range<Place>) -> Range<usize> {
        self.text.count(Count::Utf16, range.start)..self.text.count(Count::Utf16, range.end)
    }

    /// `element` as one accessible text field, as `text_input` makes one: its name, text and
    /// selection, and the actions that change them.
    pub(super) fn accessible(
        &self,
        element: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut element = element
            .role(Role::MultilineTextInput)
            .aria_label(self.label.clone())
            .aria_placeholder(self.placeholder.clone());
        for action in [
            AccessibleAction::SetValue,
            AccessibleAction::ReplaceSelectedText,
            AccessibleAction::SetTextSelection,
        ] {
            let this = cx.weak_entity();
            element = element.on_a11y_action(action, move |data, window, cx| {
                // Gone means the page closed after the screen reader read it.
                let _ = this.update(cx, |this, cx| this.asked(action, data, window, cx));
            });
        }
        // All of the text, so only for a screen reader that's there.
        if !window.is_a11y_active() {
            return element;
        }
        let shown = self.text();
        let count = |place| self.text.count(Count::Bytes, place);
        let (anchor, caret) = (count(self.selection.anchor), count(self.selection.caret));
        let text = AccessibleText::new(&shown);
        let runs = self.a11y_runs.clone();
        element
            .aria_value(shown)
            .a11y_synthetic_children(move |b| *runs.borrow_mut() = text.describe(anchor, caret, b))
    }

    pub(super) fn asked(
        &mut self,
        action: AccessibleAction,
        data: Option<&ActionData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Not while an input method composes: what it marked must stay where it is.
        if self.marked.is_some() {
            return;
        }
        match (action, data) {
            (AccessibleAction::SetValue, Some(ActionData::Value(text))) => {
                let all = Place::default()..self.text.end();
                let text = normalize_pasted(text, true);
                self.type_over(all, &text, How::AtOnce, window, cx);
            }
            (AccessibleAction::ReplaceSelectedText, Some(ActionData::Value(text))) => {
                let text = normalize_pasted(text, true);
                self.type_over(self.selection.range(), &text, How::AtOnce, window, cx);
            }
            (AccessibleAction::SetTextSelection, Some(ActionData::SetTextSelection(selection))) => {
                let text = AccessibleText::new(&self.text());
                let runs = self.a11y_runs.borrow().clone();
                let place = |at| {
                    let byte = text.offset_of(&runs, at)?;
                    Some(self.text.place(Count::Bytes, byte))
                };
                if let (Some(anchor), Some(caret)) =
                    (place(selection.anchor), place(selection.focus))
                {
                    self.select(anchor, false, cx);
                    self.select(caret, true, cx);
                    window.notify_text_selection_changed(&self.focus_handle);
                }
            }
            _ => {}
        }
    }
}

impl EntityInputHandler for TextEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.places_at(&range);
        actual.replace(self.to_utf16(&range));
        Some(self.text.slice(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.to_utf16(&self.selection.range()),
            reversed: self.selection.caret < self.selection.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.places_at(&range);
        self.select(range.start, false, cx);
        self.select(range.end, true, cx);
        window.notify_text_selection_changed(&self.focus_handle);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.length(Count::Utf16))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(marked) = self.marked.take() {
            let left = self.text.slice(marked);
            self.history.compose_ends(&left);
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.set_global(crate::text_input::YouWrote);
        let text = self.joiner.take().unwrap_or_default() + text;
        if self.marked.is_none() && !text.is_empty() && text.chars().all(waits_for_more) {
            self.joiner = Some(text);
            return;
        }
        let range = range.map_or_else(|| self.replaced(), |range| self.places_at(&range));
        self.type_over(range, &text, How::Keys, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.set_global(crate::text_input::YouWrote);
        let range = range.map_or_else(|| self.replaced(), |range| self.places_at(&range));
        let start = self.text.count(Count::Utf16, range.start);
        if !self.write(range, text, None, How::Composing, cx) {
            return window.notify_text_input_changed(&self.focus_handle);
        }
        let caret = self.text.count(Count::Utf16, self.selection.caret);
        let long = caret.saturating_sub(start);
        let place = |at: usize| self.text.place(Count::Utf16, start + at.min(long));
        self.marked = (long > 0).then(|| place(0)..place(long));
        if let Some(selected) = selected {
            self.selection.anchor = place(selected.start);
            self.selection.caret = place(selected.end);
        }
        if long == 0 {
            self.history.compose_ends("");
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.places_at(&range);
        let ix = range.start.paragraph;
        let shaped = self.shape_now(ix, window)?;
        let origin = self.seen.as_ref()?.bounds.origin + point(gpui::px(0.), self.top(ix));
        let from = shaped.caret(range.start.byte, false);
        // Of one over several rows, the first: that's where a list of candidates goes.
        let row = shaped.row_of(range.start.byte, false);
        let ends_here = range.end.paragraph == ix && range.end.byte <= shaped.row_range(row).end;
        let right = match ends_here {
            true => shaped.x(range.end.byte, row),
            false => self.width,
        };
        Some(Bounds::from_corners(
            origin + from,
            origin + point(right, from.y + shaped.row),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        let first = self.bounds_for_range(range, bounds, window, cx);
        first.into_iter().collect()
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.seen.as_ref()?.bounds.localize(&at)?;
        let (place, _) = self.place_at(at, window);
        Some(self.text.count(Count::Utf16, place))
    }
}
