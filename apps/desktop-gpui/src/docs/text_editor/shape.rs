//! How the paragraphs are measured and shaped: each as Markdown is meant to look, with what
//! makes it so still there, only quieter. Heights are kept, shaped lines aren't: GPUI keeps
//! those of the last frame.

use std::ops::Range;

use gpui::{
    Bounds, Font, FontWeight, IndentAdjustment, LineFragment, Pixels, Point, SharedString, TextRun,
    Window, WrappedLine, point, px,
};
use yapp_client_core::format;

use super::super::markdown;
use super::TextEditor;
use super::text::{Count, Height, Paragraph, Part, Place};
use crate::mention_pills::PillColors;
use crate::rich_text::{MONO, RichColors, recolor, styled_runs, underlined};
use crate::text_layout::{TextMetrics, lay_out, runs_for};
use crate::text_model::whole;

/// The words' font and size where the text is.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Look {
    pub font: Font,
    pub metrics: TextMetrics,
}

/// What the last frame showed.
pub(super) struct Seen {
    /// Where the text is in the window, all of it.
    pub bounds: Bounds<Pixels>,
    /// The part of the window it can be seen in.
    pub view: Bounds<Pixels>,
    /// The first paragraph that begins in view.
    pub first: usize,
}

/// One paragraph, ready to draw.
pub(super) struct Shaped {
    pub line: WrappedLine,
    pub row: Pixels,
    /// The byte each row begins with.
    pub rows: Vec<usize>,
}

impl Shaped {
    pub fn height(&self) -> Pixels {
        self.row * self.rows.len()
    }

    /// The row `byte` is on: where the text wraps, the one that ends there if it `ends_row`.
    pub fn row_of(&self, byte: usize, ends_row: bool) -> usize {
        let row = self.rows.partition_point(|start| *start <= byte);
        let row = row.saturating_sub(1);
        match ends_row && row > 0 && self.rows[row] == byte {
            true => row - 1,
            false => row,
        }
    }

    pub fn row_range(&self, row: usize) -> Range<usize> {
        let start = self.rows.get(row).copied().unwrap_or(self.line.len());
        start..(self.rows.get(row + 1).copied()).unwrap_or(self.line.len())
    }

    /// How far right `byte` is on `row`.
    pub fn x(&self, byte: usize, row: usize) -> Pixels {
        let line = &self.line.unwrapped_layout;
        line.x_for_index(byte) - line.x_for_index(self.row_range(row).start)
    }

    /// The top left of the caret at `byte`.
    pub fn caret(&self, byte: usize, ends_row: bool) -> Point<Pixels> {
        let row = self.row_of(byte, ends_row);
        point(self.x(byte, row), self.row * row)
    }

    fn row_at(&self, y: Pixels) -> usize {
        ((y / self.row).max(0.) as usize).min(self.rows.len() - 1)
    }

    /// The byte nearest to `at`, and whether that's the end of a row that wraps there.
    pub fn nearest(&self, at: Point<Pixels>) -> (usize, bool) {
        let row = self.row_at(at.y);
        let there = point(at.x.max(px(0.)), self.row * (row as f32 + 0.5));
        let (Ok(byte) | Err(byte)) = self.line.closest_index_for_position(there, self.row);
        let byte = whole(&self.line.text, byte);
        let range = self.row_range(row);
        (byte, byte == range.end && row + 1 < self.rows.len())
    }

    /// The byte the character under `at` begins with; right of a row, its last one.
    pub fn character_at(&self, at: Point<Pixels>) -> usize {
        let row = self.row_at(at.y);
        let there = point(at.x.max(px(0.)), self.row * (row as f32 + 0.5));
        match self.line.index_for_position(there, self.row) {
            Ok(byte) => whole(&self.line.text, byte),
            Err(end) => {
                let before = self.line.text.get(..end).unwrap_or_default();
                let last = before.char_indices().next_back();
                last.map_or(0, |(at, _)| whole(&self.line.text, at))
            }
        }
    }

    /// Where what's selected of it is, a box a row: `selected` are its bytes, and it `goes_on`
    /// in the next paragraph.
    pub fn boxes(
        &self,
        selected: Range<usize>,
        goes_on: bool,
        width: Pixels,
    ) -> Vec<Bounds<Pixels>> {
        let mut boxes = Vec::new();
        for row in 0..self.rows.len() {
            let range = self.row_range(row);
            let last = row + 1 == self.rows.len();
            if selected.start > range.end || selected.end < range.start {
                continue;
            }
            // It begins with the next row.
            if selected.start == range.end && !last {
                continue;
            }
            let from = self.x(selected.start.max(range.start), row);
            let to = match selected.end > range.end || last && goes_on {
                true => width,
                false => self.x(selected.end.min(range.end), row),
            };
            if to > from {
                let top = self.row * row;
                boxes.push(Bounds::from_corners(
                    point(from, top),
                    point(to, top + self.row),
                ));
            }
        }
        boxes
    }

    /// Where the letters of `range` are, a box a row, none wider than its letters.
    pub fn letters(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        let rows = 0..self.rows.len();
        rows.filter_map(|row| {
            let on = self.row_range(row);
            let (from, to) = (range.start.max(on.start), range.end.min(on.end));
            let (from, to) = (from < to).then(|| (self.x(from, row), self.x(to, row)))?;
            let top = self.row * row;
            Some(Bounds::from_corners(
                point(from, top),
                point(to, top + self.row),
            ))
        })
        .collect()
    }
}

/// How a paragraph is drawn.
struct Drawn {
    metrics: TextMetrics,
    runs: Vec<TextRun>,
}

/// The mark at the start of a line that makes it something, as `# ` or `- [ ] `, in bytes;
/// and how large a heading it is.
fn mark(line: &str) -> (usize, Option<u8>) {
    let indent = line.len() - line.trim_start().len();
    let words = line.trim();
    if markdown::is_line_across(words) {
        return (line.len(), None);
    }
    if let Some((level, _)) = markdown::heading(words) {
        return (indent + usize::from(level) + 1, Some(level));
    }
    if let Some((_, text)) = markdown::item(words) {
        return (indent + words.len() - text.len(), None);
    }
    (
        if words.starts_with('>') {
            indent + 1
        } else {
            0
        },
        None,
    )
}

impl TextEditor {
    /// A heading is larger, as where it's read.
    fn metrics_of(&self, paragraph: &Paragraph, look: &Look) -> TextMetrics {
        let size = &self.theme.size;
        let larger = match (paragraph.part, mark(&paragraph.text).1) {
            (Part::Words, Some(1)) => size.title + 5.0,
            (Part::Words, Some(2)) => size.title + 1.0,
            _ => return look.metrics,
        };
        let row = look.metrics.line_height * (px(larger) / look.metrics.font_size);
        TextMetrics {
            font_size: px(larger),
            line_height: row.round(),
        }
    }

    fn drawn(&self, paragraph: &Paragraph, look: &Look, rich: &RichColors) -> Drawn {
        let metrics = self.metrics_of(paragraph, look);
        let text = &paragraph.text;
        let mut font = look.font.clone();
        if paragraph.part != Part::Words {
            font.family = SharedString::new_static(MONO);
            let color = match paragraph.part {
                Part::Fence => rich.marker,
                _ => rich.text,
            };
            let runs = runs_for(text.len(), font, color, None);
            return Drawn { metrics, runs };
        }
        let (marked, heading) = mark(text);
        if heading.is_some() {
            font.weight = FontWeight::SEMIBOLD;
        }
        let runs = styled_runs(&format::page_segments(text), &font, rich);
        let runs = recolor(runs, &[(0..marked.min(text.len()), rich.marker)]);
        let named = self.named_in(paragraph).into_iter();
        let named = named.map(|p| (p.range, PillColors::of(p.named, &self.theme).text));
        let runs = recolor(runs, &named.collect::<Vec<_>>());
        Drawn { metrics, runs }
    }

    /// The paragraph shaped to the text's width, and its height kept.
    pub(super) fn shape(&mut self, ix: usize, window: &mut Window) -> Option<Shaped> {
        let look = self.look.as_ref()?;
        let paragraph = self.text.paragraphs().get(ix)?;
        let Drawn { metrics, runs } = self.drawn(paragraph, look, &self.colors().1);
        let marked = self.marked.as_ref().filter(|m| m.start.paragraph == ix);
        let marked = marked.map(|m| match m.end.paragraph == ix {
            true => m.start.byte..m.end.byte,
            false => m.start.byte..paragraph.text.len(),
        });
        let runs = underlined(runs, marked.as_ref());
        let text = paragraph.text.clone();
        let (lines, _) = lay_out(text, &runs, Some(self.width), metrics, window);
        let line = lines.into_iter().next()?.line;
        let wraps = line.wrap_boundaries().iter().filter_map(|wrap| {
            let run = line.runs().get(wrap.run_ix)?;
            Some(run.glyphs.get(wrap.glyph_ix)?.index)
        });
        let shaped = Shaped {
            rows: std::iter::once(0).chain(wraps).collect(),
            row: metrics.line_height,
            line,
        };
        let height = Height::Measured(shaped.height().into());
        self.text.set_height(ix, height);
        Some(shaped)
    }

    /// [`Self::shape`] between two frames: what's in view stays there if it turns out higher
    /// or lower than was guessed.
    pub(super) fn shape_now(&mut self, ix: usize, window: &mut Window) -> Option<Shaped> {
        if let Some(Height::Guessed(_)) = self.text.paragraphs().get(ix).map(|p| p.height) {
            self.hold();
        }
        self.shape(ix, window)
    }

    /// Get every paragraph a height at this `width`: those that have none yet, by the widths
    /// of their letters, which costs a hundredth of shaping them.
    pub(super) fn settle(&mut self, width: Pixels, window: &Window) {
        let Some(look) = self.look.clone() else {
            return;
        };
        if self.width != width {
            self.hold();
            self.width = width;
            self.text.forget_heights();
        }
        let unknown = |p: &Paragraph| p.height == Height::Unknown;
        let first = self.text.paragraphs().iter().position(unknown);
        for ix in first.unwrap_or(usize::MAX)..self.text.paragraphs().len() {
            let paragraph = &self.text.paragraphs()[ix];
            if !unknown(paragraph) {
                continue;
            }
            let metrics = self.metrics_of(paragraph, &look);
            let mut font = look.font.clone();
            if paragraph.part != Part::Words {
                font.family = SharedString::new_static(MONO);
            }
            let mut wraps = window.text_system().line_wrapper(font, metrics.font_size);
            let line = [LineFragment::text(&paragraph.text)];
            let wraps = wraps.wrap_line(&line, width, IndentAdjustment::NoIndent);
            let rows = 1 + wraps.count();
            let height = f32::from(metrics.line_height * rows);
            self.text.set_height(ix, Height::Guessed(height));
        }
    }

    pub(super) fn top(&self, ix: usize) -> Pixels {
        let above = self.text.paragraphs().iter().take(ix);
        px(above.map(|p| p.height.px()).sum())
    }

    /// The paragraph at `y` from the start of the text, and its top.
    pub(super) fn paragraph_at(&self, y: Pixels) -> (usize, Pixels) {
        let mut top = 0.0;
        for (ix, p) in self.text.paragraphs().iter().enumerate() {
            if f32::from(y) < top + p.height.px() {
                return (ix, px(top));
            }
            top += p.height.px();
        }
        let last = self.text.paragraphs().len() - 1;
        (last, self.top(last))
    }

    /// Remember where the paragraph with the caret is on screen, or else the first in view,
    /// so that the next frame draws it there whatever happens over it.
    pub(super) fn hold(&mut self) {
        let Some(seen) = self.seen.as_ref().filter(|_| self.held.is_none()) else {
            return;
        };
        let caret = self.selection.caret.paragraph;
        let top = seen.bounds.top() + self.top(caret);
        let ix = match top >= seen.view.top() && top < seen.view.bottom() {
            true => caret,
            false => seen.first.min(self.text.paragraphs().len() - 1),
        };
        self.held = Some(super::Held {
            at: self.text.count(Count::Chars, Place::new(ix, 0)),
            top: self.top(ix),
            offset: self.scroll.offset().y,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::mark;

    #[test]
    fn the_mark_of_a_line_is_what_makes_it_one() {
        for (line, marked, level) in [
            ("# Rules", 2, Some(1)),
            ("  ### Small", 6, Some(3)),
            ("#general", 0, None),
            ("- point", 2, None),
            ("  - [ ] to do", 8, None),
            ("- [x] done", 6, None),
            ("12. twelve", 4, None),
            ("> said", 1, None),
            ("---", 3, None),
            ("words - and more", 0, None),
            ("", 0, None),
        ] {
            assert_eq!(mark(line), (marked, level), "{line}");
        }
    }
}
