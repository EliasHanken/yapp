//! Text selection across message bodies: the drag state machine, the highlighted range in
//! each row, and what ⌘C copies. Toolkit-free so it can be unit tested; the element in
//! `selectable_text.rs` feeds it pointer events.

use std::ops::Range;

/// A position in the message list: row index and byte offset into that row's body.
/// Ordered by row, then offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPoint {
    pub row: usize,
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSelection {
    anchor: TextPoint,
    head: TextPoint,
    /// The mouse button is still down: pointer moves extend the selection.
    pub dragging: bool,
}

impl TextSelection {
    /// Mouse down at `at`: an empty selection that a drag extends.
    pub fn start(at: TextPoint) -> TextSelection {
        TextSelection {
            anchor: at,
            head: at,
            dragging: true,
        }
    }

    /// A whole range of one row at once (double-click word, triple-click message).
    pub fn range(row: usize, range: Range<usize>) -> TextSelection {
        TextSelection {
            anchor: TextPoint {
                row,
                offset: range.start,
            },
            head: TextPoint {
                row,
                offset: range.end,
            },
            dragging: true,
        }
    }

    /// The pointer moved to `to` while dragging.
    pub fn extend(&mut self, to: TextPoint) {
        self.head = to;
    }

    /// Mouse up.
    pub fn finish(&mut self) {
        self.dragging = false;
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Older rows were inserted above: every row index moves down by `by`.
    pub fn shift_rows(&mut self, by: usize) {
        self.anchor.row += by;
        self.head.row += by;
    }

    fn bounds(&self) -> (TextPoint, TextPoint) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// The highlighted byte range of `row`, whose body is `len` bytes; `None` if the row
    /// is outside the selection or nothing is selected.
    pub fn range_in_row(&self, row: usize, len: usize) -> Option<Range<usize>> {
        let (start, end) = self.bounds();
        if self.is_empty() || row < start.row || row > end.row {
            return None;
        }
        let from = if row == start.row { start.offset } else { 0 };
        let to = if row == end.row { end.offset } else { len };
        Some(from.min(len)..to.min(len))
    }

    /// The selected text, rows joined by line breaks; `body_of(row)` supplies each body.
    /// `None` when nothing is selected.
    pub fn copied(&self, mut body_of: impl FnMut(usize) -> Option<String>) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let (start, end) = self.bounds();
        let parts: Vec<String> = (start.row..=end.row)
            .filter_map(|row| {
                let body = body_of(row)?;
                let range = self.range_in_row(row, body.len())?;
                Some(slice_on_char_boundaries(&body, range).to_string())
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }
}

/// `s[range]`, with the start widened down and the end widened up to char boundaries.
fn slice_on_char_boundaries(s: &str, range: Range<usize>) -> &str {
    let mut start = range.start.min(s.len());
    let mut end = range.end.min(s.len()).max(start);
    while !s.is_char_boundary(start) {
        start -= 1;
    }
    while !s.is_char_boundary(end) {
        end += 1;
    }
    &s[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(row: usize, offset: usize) -> TextPoint {
        TextPoint { row, offset }
    }

    #[test]
    fn dragging_within_one_message_selects_between_anchor_and_pointer() {
        let mut s = TextSelection::start(p(3, 4));
        assert!(s.is_empty());
        s.extend(p(3, 9));
        assert_eq!(s.range_in_row(3, 20), Some(4..9));
        s.extend(p(3, 1)); // back past the anchor
        assert_eq!(s.range_in_row(3, 20), Some(1..4));
        assert!(s.dragging);
        s.finish();
        assert!(!s.dragging);
    }

    #[test]
    fn dragging_up_across_messages_highlights_every_row_in_between() {
        let mut s = TextSelection::start(p(5, 3));
        s.extend(p(2, 6)); // upwards
        assert_eq!(s.range_in_row(1, 10), None);
        assert_eq!(s.range_in_row(2, 10), Some(6..10)); // from the pointer to the end
        assert_eq!(s.range_in_row(3, 10), Some(0..10)); // whole rows between
        assert_eq!(s.range_in_row(4, 10), Some(0..10));
        assert_eq!(s.range_in_row(5, 10), Some(0..3)); // up to the anchor
        assert_eq!(s.range_in_row(6, 10), None);
    }

    #[test]
    fn copying_across_messages_joins_the_parts_with_line_breaks() {
        let bodies = ["zero", "first message", "second", "third one"];
        let mut s = TextSelection::start(p(1, 6));
        s.extend(p(3, 5));
        let copied = s.copied(|row| bodies.get(row).map(|b| b.to_string()));
        assert_eq!(copied.as_deref(), Some("message\nsecond\nthird"));
    }

    #[test]
    fn copying_keeps_line_breaks_inside_a_message_and_respects_char_boundaries() {
        let body = "héllo\nworld";
        let mut s = TextSelection::start(p(0, 2)); // inside 'é' (bytes 1..3)
        s.extend(p(0, 10));
        let copied = s.copied(|_| Some(body.to_string()));
        assert_eq!(copied.as_deref(), Some("éllo\nwor"));
        assert_eq!(
            TextSelection::start(p(0, 2)).copied(|_| Some(body.into())),
            None
        );
    }

    #[test]
    fn a_whole_range_can_be_selected_at_once() {
        let s = TextSelection::range(4, 2..7);
        assert_eq!(s.range_in_row(4, 10), Some(2..7));
        assert!(!s.is_empty());
    }

    #[test]
    fn rows_shift_when_older_messages_load_above() {
        let mut s = TextSelection::start(p(2, 1));
        s.extend(p(4, 3));
        s.shift_rows(100);
        assert_eq!(s.range_in_row(102, 10), Some(1..10));
        assert_eq!(s.range_in_row(104, 10), Some(0..3));
        assert_eq!(s.range_in_row(2, 10), None);
    }
}
