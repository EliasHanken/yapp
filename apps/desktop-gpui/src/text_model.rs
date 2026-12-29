//! Toolkit-free text helpers for [`crate::text_input::TextInput`]: newline handling,
//! hard-line lookup and scroll-to-cursor. Kept apart from GPUI so they can be unit tested.

/// Clipboard text as the input stores it: CRLF and lone CR become LF; a single-line input
/// turns line breaks into spaces.
pub fn normalize_pasted(text: &str, multiline: bool) -> String {
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    if multiline { lf } else { lf.replace('\n', " ") }
}

/// `text` with `range` (byte offsets) replaced by `new`, and the offset just after it;
/// `None` for a range that isn't in the text or cuts a character.
pub fn splice(text: &str, range: std::ops::Range<usize>, new: &str) -> Option<(String, usize)> {
    let (before, after) = (text.get(..range.start)?, text.get(range.end..)?);
    if range.start > range.end {
        return None;
    }
    Some((format!("{before}{new}{after}"), range.start + new.len()))
}

/// The least of `from` to replace, and what with, to make it `to`.
pub fn difference<'a>(from: &str, to: &'a str) -> (std::ops::Range<usize>, &'a str) {
    let same = |a: &[u8], b: &[u8]| a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let start = same(from.as_bytes(), to.as_bytes());
    let start = from.floor_char_boundary(start);
    let same_at_end = (from[start..].bytes().rev())
        .zip(to[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let end = from.ceil_char_boundary(from.len() - same_at_end);
    (start..end, &to[start..to.len() - (from.len() - end)])
}

/// Byte offset where each hard (`\n`-separated) line starts. Always starts with 0.
pub fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

/// Index of the hard line containing `offset`, given [`line_starts`].
pub fn line_for_offset(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|&s| s <= offset).saturating_sub(1)
}

/// `offset`, or the place before it that's in `text` and between two characters as people see
/// them: an emoji of several parts is one.
pub fn whole(text: &str, offset: usize) -> usize {
    use unicode_segmentation::GraphemeCursor;
    let at = text.floor_char_boundary(offset);
    let mut cursor = GraphemeCursor::new(at, text.len(), true);
    match cursor.is_boundary(text, 0) {
        Ok(false) => cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0),
        _ => at,
    }
}

/// The word (Unicode word boundaries), or whatever else, that the character at `offset` is in;
/// at the end of the text, the last. Never a line break: there it's empty.
pub fn word_range(text: &str, offset: usize) -> std::ops::Range<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut last = 0..0;
    for (start, word) in text.split_word_bound_indices() {
        last = start..start + word.len();
        if last.contains(&offset) {
            break;
        }
    }
    match text[last.clone()].contains(['\n', '\r']) {
        true => offset..offset,
        false => last,
    }
}

/// New scroll position for a viewport of height `viewport` so that `top..bottom` (content
/// coordinates) is visible, moving as little as possible.
pub fn reveal(scroll: f32, top: f32, bottom: f32, viewport: f32) -> f32 {
    let scroll = if bottom > scroll + viewport {
        bottom - viewport
    } else if top < scroll {
        top
    } else {
        scroll
    };
    scroll.max(0.0)
}

/// How a password input shows its text: one bullet per character. Layout and hit
/// testing happen on [`Mask::text`]; offsets convert between it and the real text.
pub struct Mask {
    /// Byte offset of each char boundary in the real text, including the end.
    boundaries: Vec<usize>,
}

pub const BULLET: char = '•';

impl Mask {
    pub fn new(real: &str) -> Mask {
        let boundaries = real
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(real.len()))
            .collect();
        Mask { boundaries }
    }

    fn chars(&self) -> usize {
        self.boundaries.len() - 1
    }

    pub fn text(&self) -> String {
        std::iter::repeat_n(BULLET, self.chars()).collect()
    }

    /// Real byte offset (a char boundary) → displayed byte offset.
    pub fn shown_offset(&self, real: usize) -> usize {
        self.boundaries.partition_point(|&b| b < real) * BULLET.len_utf8()
    }

    /// Displayed byte offset → real byte offset, clamped to the end.
    pub fn real_offset(&self, shown: usize) -> usize {
        let chars = (shown / BULLET.len_utf8()).min(self.chars());
        self.boundaries[chars]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splicing_replaces_a_range_and_puts_the_cursor_after() {
        assert_eq!(
            splice("see :piz", 4..8, "🍕"),
            Some(("see 🍕".to_owned(), 8))
        );
        assert_eq!(splice("ab", 1..1, "x"), Some(("axb".to_owned(), 2)));
        assert_eq!(splice("é", 1..2, "x"), None, "inside a character");
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = 2..1;
        assert_eq!(splice("ab", backwards, "x"), None, "backwards");
        assert_eq!(splice("ab", 1..9, "x"), None, "past the end");
    }

    #[test]
    fn the_difference_between_two_texts_is_one_replacement_that_cuts_no_character() {
        // é and è share their first byte, è and ਨ their last.
        for (from, to) in [
            ("make it big", "make it **big**"),
            ("aa", "aaa"),
            ("aé", "aè"),
            ("\u{e8}", "\u{a28}"),
            ("", "x"),
            ("same", "same"),
            ("aba", "a"),
        ] {
            let (range, new) = difference(from, to);
            let (made, _) = splice(from, range, new).expect("whole characters");
            assert_eq!(made, to);
        }
        assert_eq!(difference("same", "same"), (4..4, ""));
        assert_eq!(difference("run ls", "run `ls`"), (4..6, "`ls`"));
    }

    #[test]
    fn masked_text_shows_one_bullet_per_character_and_maps_offsets_both_ways() {
        let m = Mask::new("aé😀b");
        assert_eq!(m.text(), "••••");
        // Real byte offsets of char boundaries 0, 1, 3, 7, 8 ↔ displayed 0, 3, 6, 9, 12.
        for (real, shown) in [(0, 0), (1, 3), (3, 6), (7, 9), (8, 12)] {
            assert_eq!(m.shown_offset(real), shown, "shown_offset({real})");
            assert_eq!(m.real_offset(shown), real, "real_offset({shown})");
        }
        assert_eq!(m.real_offset(99), 8, "past the end clamps to the end");
        assert_eq!(Mask::new("").text(), "");
    }

    #[test]
    fn pasted_line_breaks_survive_in_multiline_inputs() {
        assert_eq!(normalize_pasted("a\r\nb\rc\nd", true), "a\nb\nc\nd");
    }

    #[test]
    fn pasted_line_breaks_become_spaces_in_single_line_inputs() {
        assert_eq!(normalize_pasted("a\r\nb\rc\nd", false), "a b c d");
    }

    #[test]
    fn line_starts_mark_each_hard_line() {
        assert_eq!(line_starts(""), vec![0]);
        assert_eq!(line_starts("ab"), vec![0]);
        assert_eq!(line_starts("ab\ncd\n"), vec![0, 3, 6]);
    }

    #[test]
    fn offsets_map_to_their_hard_line() {
        let starts = [0, 3, 6];
        assert_eq!(line_for_offset(&starts, 0), 0);
        assert_eq!(line_for_offset(&starts, 2), 0);
        assert_eq!(line_for_offset(&starts, 3), 1);
        assert_eq!(line_for_offset(&starts, 5), 1);
        assert_eq!(line_for_offset(&starts, 6), 2);
        assert_eq!(line_for_offset(&starts, 99), 2);
    }

    #[test]
    fn word_range_covers_the_word_under_the_offset() {
        let text = "hello wide world";
        assert_eq!(word_range(text, 8), 6..10); // inside "wide"
        assert_eq!(word_range(text, 6), 6..10); // at its start
        assert_eq!(word_range(text, 0), 0..5);
        assert_eq!(word_range(text, 16), 11..16); // end of text: the last word
        assert_eq!(word_range("", 0), 0..0);
    }

    #[test]
    fn a_whole_place_is_in_the_text_and_between_characters() {
        // A letter, a family of three joined into one, and an e with its accent apart.
        let family = "\u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f466}";
        let text = format!("a{family}e\u{301}");
        let after = 1 + family.len();
        for at in 0..text.len() + 9 {
            let place = whole(&text, at);
            let known = [0, 1, after, text.len()];
            let before = known.into_iter().rfind(|k| *k <= at);
            assert_eq!(Some(place), before, "{at}");
        }
        assert_eq!(whole("", 3), 0);
    }

    #[test]
    fn word_range_never_takes_a_line_break() {
        let text = "one\r\n\ntwo\n";
        assert_eq!(word_range(text, 3), 3..3);
        assert_eq!(word_range(text, 5), 5..5);
        assert_eq!(word_range(text, 6), 6..9);
        assert_eq!(word_range(text, 10), 10..10); // the end of the text
    }

    #[test]
    fn scrolling_reveals_the_cursor_and_otherwise_stays_put() {
        // Viewport 100 tall, scrolled to 50: shows 50..150.
        assert_eq!(reveal(50.0, 60.0, 80.0, 100.0), 50.0); // already visible
        assert_eq!(reveal(50.0, 160.0, 180.0, 100.0), 80.0); // below: bottom aligns
        assert_eq!(reveal(50.0, 20.0, 40.0, 100.0), 20.0); // above: top aligns
        assert_eq!(reveal(50.0, -5.0, 15.0, 100.0), 0.0); // never negative
    }
}
