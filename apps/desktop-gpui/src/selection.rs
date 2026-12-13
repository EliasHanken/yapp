//! Text selection inside one message body: the drag state machine and what ⌘C copies.
//! Toolkit-free so it can be unit tested; the element in `selectable_text.rs` feeds it.

use std::ops::Range;

/// A selection in the body of message `message` (its local id), in byte offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSelection {
    pub message: i64,
    anchor: usize,
    head: usize,
    /// The mouse button is still down.
    pub dragging: bool,
}

impl TextSelection {
    /// Mouse down at `offset`.
    pub fn start(message: i64, offset: usize) -> TextSelection {
        TextSelection {
            message,
            anchor: offset,
            head: offset,
            dragging: true,
        }
    }

    /// The pointer moved to `offset` while dragging.
    pub fn extend(&mut self, offset: usize) {
        self.head = offset;
    }

    /// Mouse up.
    pub fn finish(&mut self) {
        self.dragging = false;
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// The selected part of `body`, widened to character boundaries; `None` if empty.
    pub fn copied(&self, body: &str) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let Range { start, end } = self.range();
        let end = end.min(body.len());
        let start = floor_boundary(body, start.min(end));
        let end = ceil_boundary(body, end);
        (start < end).then(|| body[start..end].to_string())
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_selects_between_anchor_and_pointer_in_either_direction() {
        let mut s = TextSelection::start(7, 4);
        assert!(s.is_empty());
        s.extend(9);
        assert_eq!(s.range(), 4..9);
        s.extend(1); // drag back past the anchor
        assert_eq!(s.range(), 1..4);
        assert!(s.dragging);
        s.finish();
        assert!(!s.dragging);
        assert_eq!(s.message, 7);
    }

    #[test]
    fn copied_text_is_the_selected_slice_with_line_breaks() {
        let body = "first line\nsecond line";
        let mut s = TextSelection::start(1, 6);
        s.extend(17);
        assert_eq!(s.copied(body), Some("line\nsecond".to_string()));
    }

    #[test]
    fn empty_or_out_of_range_selections_copy_safely() {
        let body = "héllo"; // 'é' is two bytes: offsets 1..3
        assert_eq!(TextSelection::start(1, 2).copied(body), None);
        let mut s = TextSelection::start(1, 2); // inside 'é'
        s.extend(99);
        assert_eq!(s.copied(body), Some("éllo".to_string()));
    }
}
