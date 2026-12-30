//! Words the server found in the text of pages: how the piece of text around them shows, and where
//! they are in a page that was opened for them.

use std::ops::Range;

use yapp_domain::SearchWords;

use super::said;

/// A piece of a page as it reads, on one line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Piece {
    pub(super) text: String,
    /// The words that were looked for in it, in order.
    pub(super) marks: Vec<Range<usize>>,
}

impl Piece {
    /// Of `markdown`, cut out of a page: without its markup.
    pub(super) fn of(markdown: &str, words: &SearchWords) -> Piece {
        let blocks = said::read(markdown);
        let texts = blocks.iter().flat_map(|block| &block.texts);
        let all = texts.flat_map(|text| text.text.split_whitespace());
        let text = all.collect::<Vec<_>>().join(" ");
        let marks = words.places(&text).into_iter().map(|place| place.at);
        Piece {
            marks: marks.collect(),
            text,
        }
    }
}

/// Words to go to in a page that's being opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Wanted {
    pub(super) words: SearchWords,
    /// Where one of them was when the page was searched, in characters.
    pub(super) at: usize,
}

impl Wanted {
    /// Where they are in `text`, in bytes: the one nearest to where it was, as others may have
    /// written there since. `None` if none is there any more.
    pub(super) fn find(&self, text: &str) -> Option<Range<usize>> {
        let was = text.char_indices().nth(self.at);
        let was = was.map_or(text.len(), |(at, _)| at);
        let places = self.words.places(text).into_iter().map(|place| place.at);
        places.min_by_key(|place| place.start.abs_diff(was))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_reads_without_its_markup() {
        let words = SearchWords::typed("save zul");
        let piece = Piece::of("## Old **saves**\n\n- [ ] [Zul](https://a.example)", &words);
        assert_eq!(piece.text, "Old saves Zul");
        let marked: Vec<&str> = (piece.marks.iter())
            .map(|mark| &piece.text[mark.clone()])
            .collect();
        assert_eq!(marked, ["save", "Zul"]);
        // Cut within its markup, it's still what was found.
        let cut = Piece::of("…and **the saves are…", &words);
        assert_eq!(cut.text, "…and **the saves are…");
    }

    #[test]
    fn the_words_are_found_again_where_they_moved_to() {
        let find = |text: &str, at| {
            let words = SearchWords::typed("øl");
            Wanted { words, at }.find(text)
        };
        assert_eq!(find("øl og øl", 6), Some(7..10));
        assert_eq!(find("Først: øl og øl", 6), Some(8..11));
        assert_eq!(find("øl", 400), Some(0..3), "most of it is gone");
        assert_eq!(find("vann", 0), None);
    }
}
