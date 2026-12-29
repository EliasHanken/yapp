//! A page's text as the editor holds it: a list of paragraphs (what's between two line
//! breaks), so that a letter typed touches one of them and not the whole page. Without GPUI.
//!
//! A [`Place`] is a paragraph and a byte in it. Outside the editor places are counted
//! otherwise: edits count characters (Rust's `char`) from the start of the page, input
//! methods UTF-16 units. Both count a line break as one.

use std::ops::Range;

use gpui::SharedString;
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation as _};
use yapp_domain::code_blocks;

/// Between two characters of a page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    pub paragraph: usize,
    /// In the paragraph, in bytes, never inside a character.
    pub byte: usize,
}

impl Place {
    pub fn new(paragraph: usize, byte: usize) -> Place {
        Place { paragraph, byte }
    }
}

/// How high a paragraph is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Height {
    Unknown,
    /// By the widths of its letters: until it's first in view.
    Guessed(f32),
    /// As it was shaped.
    Measured(f32),
}

impl Height {
    pub fn px(self) -> f32 {
        match self {
            Height::Unknown => 0.0,
            Height::Guessed(px) | Height::Measured(px) => px,
        }
    }
}

/// How a paragraph is meant, where that hangs on others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Part {
    #[default]
    Words,
    /// The line that starts or ends a code block.
    Fence,
    Code,
}

#[derive(Clone, Debug)]
pub(super) struct Paragraph {
    pub text: SharedString,
    /// How long it is, in `char`s and in UTF-16 units, without its line break.
    chars: usize,
    utf16: usize,
    pub part: Part,
    pub height: Height,
}

impl Paragraph {
    fn new(text: String) -> Paragraph {
        Paragraph {
            chars: text.chars().count(),
            utf16: text.encode_utf16().count(),
            text: text.into(),
            part: Part::Words,
            height: Height::Unknown,
        }
    }

    fn may_be_a_fence(&self) -> bool {
        self.text.trim_start_matches(' ').starts_with("```")
    }
}

/// How places are counted from the start of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Count {
    Bytes,
    Chars,
    Utf16,
}

impl Count {
    fn paragraph(self, p: &Paragraph) -> usize {
        match self {
            Count::Bytes => p.text.len(),
            Count::Chars => p.chars,
            Count::Utf16 => p.utf16,
        }
    }

    fn of(self, text: &str) -> usize {
        match self {
            Count::Bytes => text.len(),
            Count::Chars => text.chars().count(),
            Count::Utf16 => text.encode_utf16().count(),
        }
    }

    /// The byte in `text` that `n` counts to; one inside a character is its start.
    fn byte(self, text: &str, n: usize) -> usize {
        match self {
            Count::Bytes => text.floor_char_boundary(n),
            Count::Chars => (text.char_indices().nth(n)).map_or(text.len(), |(at, _)| at),
            Count::Utf16 => {
                let mut counted = 0;
                for (at, c) in text.char_indices() {
                    if counted + c.len_utf16() > n {
                        return at;
                    }
                    counted += c.len_utf16();
                }
                text.len()
            }
        }
    }
}

/// Never without a paragraph: an empty page has one that's empty.
#[derive(Debug)]
pub(super) struct PageText {
    paragraphs: Vec<Paragraph>,
}

impl PageText {
    pub fn new(text: &str) -> PageText {
        let paragraphs = text.split('\n').map(|p| Paragraph::new(p.to_owned()));
        let mut page = PageText {
            paragraphs: paragraphs.collect(),
        };
        page.find_code();
        page
    }

    pub fn paragraphs(&self) -> &[Paragraph] {
        &self.paragraphs
    }

    pub fn set_height(&mut self, paragraph: usize, height: Height) {
        if let Some(p) = self.paragraphs.get_mut(paragraph) {
            p.height = height;
        }
    }

    pub fn forget_heights(&mut self) {
        for p in &mut self.paragraphs {
            p.height = Height::Unknown;
        }
    }

    /// The text of `paragraph`; empty for one that isn't there.
    pub fn line(&self, paragraph: usize) -> &str {
        self.paragraphs.get(paragraph).map_or("", |p| &p.text)
    }

    pub fn is_empty(&self) -> bool {
        self.paragraphs.len() == 1 && self.line(0).is_empty()
    }

    pub fn end(&self) -> Place {
        let last = self.paragraphs.len() - 1;
        Place::new(last, self.line(last).len())
    }

    pub fn whole(&self) -> String {
        self.slice(Place::default()..self.end())
    }

    /// `place`, or the nearest before it that is in the text.
    pub fn within(&self, place: Place) -> Place {
        match self.paragraphs.get(place.paragraph) {
            Some(p) => Place::new(place.paragraph, p.text.floor_char_boundary(place.byte)),
            None => self.end(),
        }
    }

    pub fn slice(&self, range: Range<Place>) -> String {
        let (from, to) = (self.within(range.start), self.within(range.end));
        if from >= to {
            return String::new();
        }
        if from.paragraph == to.paragraph {
            return self.line(from.paragraph)[from.byte..to.byte].to_owned();
        }
        let mut out = self.line(from.paragraph)[from.byte..].to_owned();
        for paragraph in from.paragraph + 1..to.paragraph {
            out.push('\n');
            out.push_str(self.line(paragraph));
        }
        out.push('\n');
        out.push_str(&self.line(to.paragraph)[..to.byte]);
        out
    }

    /// Put `new` in place of `range`, and say where it ends.
    pub fn replace(&mut self, range: Range<Place>, new: &str) -> Place {
        let from = self.within(range.start);
        let to = self.within(range.end).max(from);
        let before = &self.line(from.paragraph)[..from.byte];
        let after = &self.line(to.paragraph)[to.byte..];
        let mut lines: Vec<String> = new.split('\n').map(str::to_owned).collect();
        lines[0].insert_str(0, before);
        let last = lines.len() - 1;
        let end = Place::new(from.paragraph + last, lines[last].len());
        lines[last].push_str(after);
        let made: Vec<_> = lines.into_iter().map(Paragraph::new).collect();
        // Next to code or a fence, others may be code now, or not any more.
        let gone = &self.paragraphs[from.paragraph.saturating_sub(1)..=to.paragraph];
        let look = gone.iter().any(|p| p.part != Part::Words)
            || made.iter().any(Paragraph::may_be_a_fence);
        (self.paragraphs).splice(from.paragraph..=to.paragraph, made);
        if look {
            self.find_code();
        }
        end
    }

    /// Say of each paragraph whether it's in a code block. Only the lines that can start or
    /// end one matter to that, so only those are read.
    fn find_code(&mut self) {
        let mut fences = String::new();
        let mut starts = Vec::with_capacity(self.paragraphs.len());
        for (i, p) in self.paragraphs.iter().enumerate() {
            if i > 0 {
                fences.push('\n');
            }
            starts.push(fences.len());
            if p.may_be_a_fence() {
                fences.push_str(&p.text);
            }
        }
        let mut parts = vec![Part::Words; self.paragraphs.len()];
        for block in code_blocks(&fences) {
            let on = |byte| starts.partition_point(|s| *s <= byte).saturating_sub(1);
            let (first, last) = (on(block.range.start), on(block.range.end));
            parts[first..=last].fill(Part::Code);
            parts[first] = Part::Fence;
            if block.closed {
                parts[last] = Part::Fence;
            }
        }
        for (p, part) in self.paragraphs.iter_mut().zip(parts) {
            if p.part != part {
                (p.part, p.height) = (part, Height::Unknown);
            }
        }
    }

    /// How far `place` is from the start.
    pub fn count(&self, count: Count, place: Place) -> usize {
        let place = self.within(place);
        let before = self.paragraphs[..place.paragraph].iter();
        let before: usize = before.map(|p| count.paragraph(p) + 1).sum();
        before + count.of(&self.line(place.paragraph)[..place.byte])
    }

    pub fn length(&self, count: Count) -> usize {
        let all = self.paragraphs.iter().map(|p| count.paragraph(p) + 1);
        all.sum::<usize>() - 1
    }

    /// The place `n` from the start, or the end of the text.
    pub fn place(&self, count: Count, n: usize) -> Place {
        let mut left = n;
        for (i, p) in self.paragraphs.iter().enumerate() {
            let long = count.paragraph(p);
            if left <= long {
                return Place::new(i, count.byte(&p.text, left));
            }
            left -= long + 1;
        }
        self.end()
    }

    /// One character back, as people see them: an emoji of several parts is one, and so is a
    /// line break.
    pub fn before(&self, place: Place) -> Place {
        let place = self.within(place);
        if place.byte == 0 {
            return match place.paragraph.checked_sub(1) {
                Some(above) => Place::new(above, self.line(above).len()),
                None => place,
            };
        }
        let line = self.line(place.paragraph);
        let mut cursor = GraphemeCursor::new(place.byte, line.len(), true);
        let byte = cursor.prev_boundary(line, 0).ok().flatten().unwrap_or(0);
        Place::new(place.paragraph, byte)
    }

    pub fn after(&self, place: Place) -> Place {
        let place = self.within(place);
        let line = self.line(place.paragraph);
        if place.byte == line.len() {
            return match place.paragraph + 1 < self.paragraphs.len() {
                true => Place::new(place.paragraph + 1, 0),
                false => place,
            };
        }
        let mut cursor = GraphemeCursor::new(place.byte, line.len(), true);
        let next = cursor.next_boundary(line, 0).ok().flatten();
        Place::new(place.paragraph, next.unwrap_or(line.len()))
    }

    /// The start of the word before `place`, over the spaces between.
    pub fn word_before(&self, place: Place) -> Place {
        let place = self.within(place);
        if place.byte == 0 {
            return self.before(place);
        }
        let line = &self.line(place.paragraph)[..place.byte];
        let word = (line.split_word_bound_indices().rev()).find(|(_, w)| !w.trim().is_empty());
        Place::new(place.paragraph, word.map_or(0, |(at, _)| at))
    }

    /// Where the next word begins, as on Windows and Linux, or with `ends` where this one or
    /// the next ends, as on macOS.
    pub fn word_after(&self, place: Place, ends: bool) -> Place {
        let place = self.within(place);
        let line = &self.line(place.paragraph)[place.byte..];
        if line.is_empty() {
            return self.after(place);
        }
        let mut words = (line.split_word_bound_indices()).filter(|(_, w)| !w.trim().is_empty());
        let to = match ends {
            true => words.next().map(|(at, word)| at + word.len()),
            false => words.map(|(at, _)| at).find(|at| *at > 0),
        };
        Place::new(place.paragraph, place.byte + to.unwrap_or(line.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# Räume\n\nHi 👩‍👩‍👦 you\nlast";

    #[test]
    fn a_page_is_its_paragraphs_and_the_text_again() {
        for text in ["", "one", "\n", "a\n\nb\n", TEXT] {
            let page = PageText::new(text);
            assert_eq!(page.whole(), text);
            assert_eq!(page.length(Count::Bytes), text.len());
            assert_eq!(page.length(Count::Chars), text.chars().count());
            assert_eq!(page.length(Count::Utf16), text.encode_utf16().count());
        }
        assert!(PageText::new("").is_empty());
        assert!(!PageText::new("\n").is_empty());
    }

    #[test]
    fn places_count_the_same_there_and_back() {
        let page = PageText::new(TEXT);
        for (byte, _) in TEXT.char_indices() {
            let place = page.place(Count::Bytes, byte);
            let before = &TEXT[..byte];
            let (chars, utf16) = (before.chars().count(), before.encode_utf16().count());
            assert_eq!(page.count(Count::Bytes, place), byte);
            assert_eq!(page.count(Count::Chars, place), chars);
            assert_eq!(page.count(Count::Utf16, place), utf16);
            assert_eq!(page.place(Count::Chars, chars), place);
            assert_eq!(page.place(Count::Utf16, utf16), place);
        }
        assert_eq!(page.place(Count::Chars, 9_999), page.end());
        assert_eq!(page.within(Place::new(99, 3)), page.end());
        assert_eq!(
            page.within(Place::new(0, 4)),
            Place::new(0, 3),
            "inside an ä"
        );
    }

    #[test]
    fn replacing_joins_and_parts_paragraphs() {
        let mut page = PageText::new("one\ntwo\nthree");
        let end = page.replace(Place::new(0, 2)..Place::new(2, 2), "X\nY");
        assert_eq!(page.whole(), "onX\nYree");
        assert_eq!(end, Place::new(1, 1));
        let end = page.replace(Place::default()..page.end(), "");
        assert_eq!((page.whole().as_str(), end), ("", Place::default()));
        #[allow(clippy::reversed_empty_ranges)]
        page.replace(Place::new(7, 7)..Place::new(0, 0), "safe");
        assert_eq!(page.whole(), "safe");
    }

    #[test]
    fn a_slice_is_the_text_between() {
        let page = PageText::new("one\ntwo\nthree");
        assert_eq!(
            page.slice(Place::new(0, 1)..Place::new(2, 2)),
            "ne\ntwo\nth"
        );
        assert_eq!(page.slice(Place::new(1, 0)..Place::new(1, 2)), "tw");
        assert_eq!(page.slice(page.end()..page.end()), "");
    }

    #[test]
    fn a_step_is_a_whole_emoji_or_a_line_break() {
        let page = PageText::new("a👩‍👩‍👦\nb");
        let emoji = Place::new(0, 1);
        let line_end = Place::new(0, page.line(0).len());
        assert_eq!(page.after(emoji), line_end);
        assert_eq!(page.before(line_end), emoji);
        assert_eq!(page.after(line_end), Place::new(1, 0));
        assert_eq!(page.before(Place::new(1, 0)), line_end);
        assert_eq!(page.before(Place::default()), Place::default());
        assert_eq!(page.after(page.end()), page.end());
    }

    #[test]
    fn a_step_by_word_goes_over_the_spaces() {
        let page = PageText::new("say  hello, you\nend");
        let at = |byte| Place::new(0, byte);
        assert_eq!(page.word_after(at(0), false), at(5));
        assert_eq!(page.word_after(at(5), false), at(10), "the comma");
        assert_eq!(page.word_after(at(1), true), at(3));
        assert_eq!(page.word_after(at(3), true), at(10));
        assert_eq!(page.word_after(at(12), false), at(15), "no further");
        assert_eq!(page.word_after(at(15), false), Place::new(1, 0));
        assert_eq!(page.word_before(at(5)), at(0));
        assert_eq!(page.word_before(at(8)), at(5));
        assert_eq!(page.word_before(Place::new(1, 0)), at(15));
    }

    #[test]
    fn code_is_found_as_the_page_changes() {
        let parts = |page: &PageText| -> String {
            let parts = page.paragraphs().iter().map(|p| match p.part {
                Part::Words => 'w',
                Part::Fence => 'f',
                Part::Code => 'c',
            });
            parts.collect()
        };
        let mut page = PageText::new("a\n```rust\nlet x;\n```\nb\nc");
        assert_eq!(parts(&page), "wfcfww");
        // The end of the block goes: the rest is code.
        page.replace(Place::new(3, 0)..Place::new(3, 3), "");
        assert_eq!(parts(&page), "wfcccc");
        page.replace(Place::new(4, 0)..Place::new(4, 1), "```");
        assert_eq!(parts(&page), "wfccfw");
        // A line put into it is code as well.
        page.replace(Place::new(2, 0)..Place::new(2, 0), "one\ntwo");
        assert_eq!(parts(&page), "wfcccfw");
        page.replace(Place::new(1, 0)..Place::new(1, 7), "");
        assert_eq!(parts(&page), "wwwwwfc", "the last fence begins one now");
    }
}
