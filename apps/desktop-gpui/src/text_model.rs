//! Toolkit-free text helpers for [`crate::text_input::TextInput`]: newline handling,
//! hard-line lookup and scroll-to-cursor. Kept apart from GPUI so they can be unit tested.

/// Clipboard text as the input stores it: CRLF and lone CR become LF; a single-line input
/// turns line breaks into spaces.
pub fn normalize_pasted(text: &str, multiline: bool) -> String {
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    if multiline { lf } else { lf.replace('\n', " ") }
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn scrolling_reveals_the_cursor_and_otherwise_stays_put() {
        // Viewport 100 tall, scrolled to 50: shows 50..150.
        assert_eq!(reveal(50.0, 60.0, 80.0, 100.0), 50.0); // already visible
        assert_eq!(reveal(50.0, 160.0, 180.0, 100.0), 80.0); // below: bottom aligns
        assert_eq!(reveal(50.0, 20.0, 40.0, 100.0), 20.0); // above: top aligns
        assert_eq!(reveal(50.0, -5.0, 15.0, 100.0), 0.0); // never negative
    }
}
