//! What a text field tells assistive technology (#9): its role, name and text, where the
//! caret and selection are, and the actions that let a screen reader, Voice Control or a
//! dictation tool set the text or the selection.
//!
//! AccessKit reads a field's selection, caret and character count only from text-run
//! children; without them macOS reports no `AXSelectedTextRange` or
//! `AXNumberOfCharacters`. Everything works on the text as shown, so a password field
//! describes its bullets and never its characters.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::accesskit::{ActionData, Node, NodeId, Role, TextPosition, TextSelection};
use gpui::{
    A11ySubtreeBuilder, AccessibleAction, Context, Div, SharedString, Stateful,
    StatefulInteractiveElement as _, Window, prelude::FluentBuilder as _,
};
use unicode_segmentation::UnicodeSegmentation;

use super::{CaretMoved, TextInput};
use crate::text_model::normalize_pasted;

/// The ids of a field's text-run nodes in the last tree, in order. Written while the
/// tree is built and read when an action names a position in one of them.
pub(crate) type RunIds = Rc<RefCell<Vec<NodeId>>>;

impl TextInput {
    /// Names the field for assistive technology, such as the label shown beside it.
    /// Without one, the placeholder names it.
    pub fn set_label(&mut self, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        let label = Some(label.into());
        if self.label != label {
            self.label = label;
            cx.notify();
        }
    }

    /// `element` (the input's root) as one accessible text field: role, name, text,
    /// selection, and the actions that edit it.
    pub(super) fn accessible(
        &self,
        element: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let role = if self.masked {
            Role::PasswordInput
        } else if self.multiline {
            Role::MultilineTextInput
        } else {
            Role::TextInput
        };
        let name = self
            .label
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());
        let mut element = element
            .role(role)
            .when(!name.is_empty(), |d| d.aria_label(name))
            .aria_placeholder(self.placeholder.clone());
        for action in [
            AccessibleAction::SetValue,
            AccessibleAction::ReplaceSelectedText,
            AccessibleAction::SetTextSelection,
        ] {
            let this = cx.weak_entity();
            element = element.on_a11y_action(action, move |data, window, cx| {
                // Gone means the field closed after the screen reader read it: nothing to do.
                let _ = this.update(cx, |input, cx| {
                    input.handle_accessible_action(action, data, window, cx)
                });
            });
        }
        // The value and its runs copy and split the whole text: only for a connected
        // screen reader, not on every frame of typing.
        if !window.is_a11y_active() {
            return element;
        }
        let shown = self.shown_text();
        let anchor = if self.selection_reversed {
            self.selected_range.end
        } else {
            self.selected_range.start
        };
        let (anchor, focus) = (self.shown(anchor), self.shown(self.cursor_offset()));
        let text = AccessibleText::new(&shown);
        let runs = self.a11y_runs.clone();
        element
            .aria_value(shown)
            .a11y_synthetic_children(move |b| *runs.borrow_mut() = text.describe(anchor, focus, b))
    }

    /// Does what assistive technology asked: set the text (as Voice Control and password
    /// managers do), insert at the caret, or move the caret or selection.
    pub(super) fn handle_accessible_action(
        &mut self,
        action: AccessibleAction,
        data: Option<&ActionData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (action, data) {
            (AccessibleAction::SetValue, Some(ActionData::Value(text))) => {
                self.replace(
                    0..self.content.len(),
                    &normalize_pasted(text, self.multiline),
                    cx,
                );
                window.notify_text_input_changed(&self.focus_handle);
            }
            // Setting `AXSelectedText` (how dictation tools insert) should arrive as this, but
            // accesskit_macos 0.26 has no `setAccessibilitySelectedText:` yet, so on macOS it
            // waits for that upstream change. No other adapter sends it today.
            (AccessibleAction::ReplaceSelectedText, Some(ActionData::Value(text))) => {
                self.insert(&normalize_pasted(text, self.multiline), cx);
                window.notify_text_input_changed(&self.focus_handle);
            }
            // Not while the IME composes: the selection must stay where the marked text is.
            (AccessibleAction::SetTextSelection, Some(ActionData::SetTextSelection(_)))
                if self.marked_range.is_some() => {}
            (AccessibleAction::SetTextSelection, Some(ActionData::SetTextSelection(selection))) => {
                let text = AccessibleText::new(&self.shown_text());
                let runs = self.a11y_runs.borrow().clone();
                let (Some(anchor), Some(focus)) = (
                    text.offset_of(&runs, selection.anchor),
                    text.offset_of(&runs, selection.focus),
                ) else {
                    return;
                };
                let (anchor, focus) = (self.real(anchor), self.real(focus));
                self.select(anchor.min(focus)..anchor.max(focus), focus < anchor);
                self.history.close();
                window.notify_text_selection_changed(&self.focus_handle);
                cx.emit(CaretMoved);
                cx.notify();
            }
            _ => {}
        }
    }

    /// The text as displayed: bullets for a password, never the placeholder.
    fn shown_text(&self) -> String {
        match self.mask() {
            Some(mask) => mask.text(),
            None => self.content.to_string(),
        }
    }
}

/// One hard line of the text, its line break included: AccessKit wants a run per line.
#[derive(Debug, PartialEq)]
struct Run {
    /// Byte offset of the run in the whole text.
    start: usize,
    text: String,
    /// UTF-8 length of each character, where a character is what the caret steps over
    /// (a grapheme), as AccessKit's `character_lengths` asks.
    characters: Vec<u8>,
}

impl Run {
    fn new(start: usize, text: &str) -> Run {
        let mut characters = Vec::new();
        for grapheme in text.graphemes(true) {
            match u8::try_from(grapheme.len()) {
                Ok(len) => characters.push(len),
                // AccessKit stores lengths as bytes; a grapheme longer than 255 bytes
                // (a pile of combining marks) is described one code point at a time.
                Err(_) => characters.extend(grapheme.chars().map(|c| c.len_utf8() as u8)),
            }
        }
        Run {
            start,
            text: text.to_owned(),
            characters,
        }
    }
}

/// A field's text, split the way AccessKit describes it.
#[derive(Debug, PartialEq)]
pub(crate) struct AccessibleText {
    runs: Vec<Run>,
}

impl AccessibleText {
    /// `shown` is the text as displayed: the real text, or bullets for a password.
    pub(crate) fn new(shown: &str) -> AccessibleText {
        let mut runs = Vec::new();
        let mut start = 0;
        for line in shown.split_inclusive('\n') {
            runs.push(Run::new(start, line));
            start += line.len();
        }
        // An empty field, or a last line that is still empty, is an empty run: it's where
        // the caret sits.
        if shown.is_empty() || shown.ends_with('\n') {
            runs.push(Run::new(start, ""));
        }
        AccessibleText { runs }
    }

    /// The run and character for a byte offset; an offset inside a character counts as
    /// its start, and one past the end is the end of the last run.
    fn position(&self, offset: usize) -> (usize, usize) {
        let run = self
            .runs
            .iter()
            .rposition(|r| r.start <= offset)
            .unwrap_or(0);
        let r = &self.runs[run];
        let mut at = r.start;
        let mut character = 0;
        for len in &r.characters {
            if at + usize::from(*len) > offset {
                break;
            }
            at += usize::from(*len);
            character += 1;
        }
        (run, character)
    }

    /// The byte offset of a run's character; `None` if there is no such place.
    fn offset(&self, run: usize, character: usize) -> Option<usize> {
        let r = self.runs.get(run)?;
        if character > r.characters.len() {
            return None;
        }
        let len: usize = r.characters[..character]
            .iter()
            .map(|l| usize::from(*l))
            .sum();
        Some(r.start + len)
    }

    /// The byte offset of `position`, given the run ids [`Self::describe`] returned.
    pub(crate) fn offset_of(&self, run_ids: &[NodeId], position: TextPosition) -> Option<usize> {
        let run = run_ids.iter().position(|id| *id == position.node)?;
        self.offset(run, position.character_index)
    }

    /// Adds the runs as children of the field's node and marks the selection on it, from
    /// `anchor` (the end that stays put) to `focus` (the caret), as byte offsets. Returns
    /// the runs' ids, in order, for [`Self::offset_of`].
    pub(crate) fn describe(
        &self,
        anchor: usize,
        focus: usize,
        builder: &mut A11ySubtreeBuilder,
    ) -> Vec<NodeId> {
        let ids: Vec<NodeId> = (0..self.runs.len())
            .map(|i| builder.synthetic_node_id(i))
            .collect();
        for (id, run) in ids.iter().zip(&self.runs) {
            let mut node = Node::new(Role::TextRun);
            node.set_value(run.text.clone());
            node.set_character_lengths(run.characters.clone());
            builder.push_child(*id, node);
        }
        let at = |offset| {
            let (run, character_index) = self.position(offset);
            TextPosition {
                node: ids[run],
                character_index,
            }
        };
        builder.parent_node().set_text_selection(TextSelection {
            anchor: at(anchor),
            focus: at(focus),
        });
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(text: &AccessibleText) -> Vec<(&str, usize)> {
        text.runs
            .iter()
            .map(|r| (r.text.as_str(), r.characters.len()))
            .collect()
    }

    #[test]
    fn each_hard_line_is_a_run_that_keeps_its_line_break() {
        let text = AccessibleText::new("one\ntwo");
        assert_eq!(runs(&text), [("one\n", 4), ("two", 3)]);
    }

    #[test]
    fn an_empty_field_and_an_empty_last_line_are_empty_runs() {
        assert_eq!(runs(&AccessibleText::new("")), [("", 0)]);
        assert_eq!(runs(&AccessibleText::new("hi\n")), [("hi\n", 3), ("", 0)]);
    }

    #[test]
    fn a_character_is_what_the_caret_steps_over() {
        // "é" as e + combining accent is one character of three bytes; 👍🏽 is eight.
        let text = AccessibleText::new("e\u{301}👍🏽!");
        assert_eq!(text.runs[0].characters, [3, 8, 1]);
    }

    #[test]
    fn offsets_and_positions_convert_both_ways() {
        let text = AccessibleText::new("ab\ncd");
        for (offset, position) in [(0, (0, 0)), (2, (0, 2)), (3, (1, 0)), (5, (1, 2))] {
            assert_eq!(text.position(offset), position, "position({offset})");
            assert_eq!(text.offset(position.0, position.1), Some(offset));
        }
        assert_eq!(text.position(99), (1, 2), "past the end is the end");
        assert_eq!(text.offset(1, 3), None, "past the end of a run");
        assert_eq!(text.offset(2, 0), None, "no such run");
    }

    #[test]
    fn an_offset_inside_a_character_counts_as_its_start() {
        let text = AccessibleText::new("aé");
        assert_eq!(text.position(2), (0, 1), "inside é");
    }

    #[test]
    fn a_position_names_its_run_by_node_id() {
        let text = AccessibleText::new("ab\ncd");
        let ids = [NodeId(10), NodeId(11)];
        let at = |node, character_index| TextPosition {
            node,
            character_index,
        };
        assert_eq!(text.offset_of(&ids, at(NodeId(11), 1)), Some(4));
        assert_eq!(text.offset_of(&ids, at(NodeId(12), 0)), None, "not ours");
    }
}
