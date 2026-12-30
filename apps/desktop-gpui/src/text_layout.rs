//! Wrapped text layout shared by the text input and selectable message text: shaping
//! into stacked hard lines, offset ↔ position queries, and selection highlight quads.

use std::borrow::Cow;
use std::ops::Range;

use gpui::{
    Bounds, Font, Hsla, PaintQuad, Pixels, Point, SharedString, TextRun, UnderlineStyle, Window,
    WrappedLine, fill, point, px,
};

use crate::flags;
use crate::mention_pills::{self, pill_bounds};
use crate::rich_text::steps;
use crate::text_model::line_starts;

/// One hard line as laid out in the last frame.
pub struct LaidLine {
    /// Byte offset of the line's first character in the content.
    pub start: usize,
    /// Top of the line in content coordinates (before scrolling).
    pub y: Pixels,
    pub line: WrappedLine,
}

/// The last frame's layout: what mouse, IME and Up/Down queries are answered from.
pub struct Layout {
    pub lines: Vec<LaidLine>,
    pub line_height: Pixels,
    pub height: Pixels,
}

impl Layout {
    /// Content-coordinate position of the top-left of the row holding `offset`.
    pub fn position_for(&self, offset: usize) -> Point<Pixels> {
        let after = self.lines.partition_point(|l| l.start <= offset);
        let Some(laid) = self.lines.get(after.saturating_sub(1)) else {
            return point(px(0.), px(0.));
        };
        let local = offset.saturating_sub(laid.start).min(laid.line.len());
        let p = laid
            .line
            .position_for_index(local, self.line_height)
            .unwrap_or_default();
        point(p.x, laid.y + p.y)
    }

    /// The same for the letter that begins at `offset`: where the text wraps before it that's the
    /// start of its row, and not the end of the one above.
    fn position_of_letter(&self, offset: usize) -> Point<Pixels> {
        let at = self.position_for(offset);
        let after = self.lines.partition_point(|l| l.start <= offset);
        let Some(laid) = after.checked_sub(1).map(|ix| &self.lines[ix]) else {
            return at;
        };
        let wraps = laid.line.wrap_boundaries().iter().any(|wrap| {
            let run = laid.line.runs().get(wrap.run_ix);
            let glyph = run.and_then(|run| run.glyphs.get(wrap.glyph_ix));
            glyph.is_some_and(|glyph| laid.start + glyph.index == offset)
        });
        match wraps {
            true => point(px(0.), at.y + self.line_height),
            false => at,
        }
    }

    /// The line at content-coordinate height `y`, and how far down in it that is.
    fn line_at(&self, y: Pixels) -> Option<(&LaidLine, Pixels)> {
        let above = self.lines.iter().rev().find(|l| l.y <= y);
        let laid = above.or(self.lines.first())?;
        let height = laid.line.size(self.line_height).height;
        Some((laid, (y - laid.y).clamp(px(0.), height - px(1.))))
    }

    /// Where the character under a content-coordinate point starts, on its far half too;
    /// right of a row, its last one. An empty line's own start.
    pub fn character_at(&self, p: Point<Pixels>) -> usize {
        let Some((laid, local_y)) = self.line_at(p.y) else {
            return 0;
        };
        let at = point(p.x.max(px(0.)), local_y);
        let local = match laid.line.index_for_position(at, self.line_height) {
            Ok(i) => i,
            Err(end) => {
                let before = &laid.line.text[..end.min(laid.line.len())];
                before.char_indices().next_back().map_or(0, |(i, _)| i)
            }
        };
        laid.start + local
    }

    /// The offset closest to a content-coordinate point.
    pub fn index_for(&self, p: Point<Pixels>) -> usize {
        let Some((laid, local_y)) = self.line_at(p.y) else {
            return 0;
        };
        let local = match laid
            .line
            .closest_index_for_position(point(p.x.max(px(0.)), local_y), self.line_height)
        {
            Ok(i) | Err(i) => i,
        };
        laid.start + local.min(laid.line.len())
    }
}

/// Text runs for `len` bytes, underlining the IME's marked range.
pub fn runs_for(
    len: usize,
    font: Font,
    color: Hsla,
    marked: Option<&Range<usize>>,
) -> Vec<TextRun> {
    let run = TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let Some(marked) = marked else {
        return vec![run];
    };
    vec![
        TextRun {
            len: marked.start,
            ..run.clone()
        },
        TextRun {
            len: marked.end - marked.start,
            underline: Some(UnderlineStyle {
                color: Some(run.color),
                thickness: px(1.0),
                wavy: false,
            }),
            ..run.clone()
        },
        TextRun {
            len: len - marked.end,
            ..run
        },
    ]
    .into_iter()
    .filter(|run| run.len > 0)
    .collect()
}

/// The font size and line height text is laid out with. Read them where the element's
/// own text style applies (`request_layout`, `prepaint`): a measure closure runs later,
/// under the window's default style (16 px), and would measure the wrong text.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextMetrics {
    pub font_size: Pixels,
    pub line_height: Pixels,
}

impl TextMetrics {
    pub fn of(window: &Window) -> TextMetrics {
        TextMetrics {
            font_size: window.text_style().font_size.to_pixels(window.rem_size()),
            line_height: window.line_height(),
        }
    }
}

/// Shapes `text` wrapped to `width` (no wrapping when single-line) and stacks the lines.
/// Flags get the bundled flags font where the system has none (`flags.rs`), England,
/// Scotland and Wales spelled with its stand-ins ([`flags::for_shaping`]).
pub fn lay_out(
    text: SharedString,
    runs: &[TextRun],
    width: Option<Pixels>,
    metrics: TextMetrics,
    window: &mut Window,
) -> (Vec<LaidLine>, Pixels) {
    let TextMetrics {
        font_size,
        line_height,
    } = metrics;
    let starts = line_starts(&text);
    let flagged = flags::flag_font().and_then(|font| flags::with_flag_font(&text, runs, font));
    let runs = flagged.as_deref().unwrap_or(runs);
    // England, Scotland and Wales in the flags font's stand-ins; same offsets.
    let stood_in = match flagged.is_some().then(|| flags::for_shaping(&text)) {
        Some(Cow::Owned(stood_in)) => Some(stood_in),
        _ => None,
    };
    let text = stood_in.map_or(text, SharedString::from);
    let shaped = window
        .text_system()
        .shape_text(text, font_size, runs, width, None)
        .unwrap_or_default();
    let mut y = px(0.);
    let mut lines = Vec::with_capacity(shaped.len());
    for (line, start) in shaped.into_iter().zip(starts) {
        let height = line.size(line_height).height;
        lines.push(LaidLine { start, y, line });
        y += height;
    }
    (lines, y.max(line_height))
}

/// Text runs for `len` bytes in `color`, but each of `spans` (in order, not
/// overlapping; others are left out) in its own color.
pub fn colored_runs(
    len: usize,
    font: Font,
    color: Hsla,
    spans: &[(Range<usize>, Hsla)],
) -> Vec<TextRun> {
    let run = |len: usize, color: Hsla| TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::with_capacity(spans.len() * 2 + 1);
    let mut at = 0;
    for (span, span_color) in spans {
        if span.start < at || span.end > len || span.is_empty() {
            continue;
        }
        if span.start > at {
            runs.push(run(span.start - at, color));
        }
        runs.push(run(span.len(), *span_color));
        at = span.end;
    }
    if at < len || runs.is_empty() {
        runs.push(run(len - at, color));
    }
    runs
}

/// Highlight quads for `range`, one per visual row, with the layout drawn at `origin`
/// in an area `width` wide.
pub fn selection_quads(
    layout: &Layout,
    range: Range<usize>,
    origin: Point<Pixels>,
    width: Pixels,
    color: Hsla,
) -> Vec<PaintQuad> {
    let start = match range.is_empty() {
        true => layout.position_for(range.start),
        false => layout.position_of_letter(range.start),
    };
    let end = layout.position_for(range.end);
    let line_height = layout.line_height;
    let mut quads = Vec::new();
    let mut row_y = start.y;
    while row_y <= end.y {
        let left = if row_y == start.y { start.x } else { px(0.) };
        let right = if row_y == end.y { end.x } else { width };
        if right > left {
            quads.push(fill(
                Bounds::from_corners(
                    origin + point(left, row_y),
                    origin + point(right, row_y + line_height),
                ),
                color,
            ));
        }
        row_y += line_height;
    }
    quads
}

/// Where the letters of `ranges` (in order) are, in the layout's own place, each with which of them
/// it is: a box for each row, as wide as its letters and a little lower than the row. There are more
/// where the text goes both ways, as letters beside each other in it may then be apart. An empty
/// range at an empty line is that line, and has a narrow box.
///
/// The letters are gone through once for all of them: a long text may have thousands.
pub fn rows_of_words<T>(
    layout: &Layout,
    ranges: &[(Range<usize>, T)],
) -> Vec<(usize, Bounds<Pixels>)> {
    rows_within(layout, ranges, layout.line_height * 0.1)
}

/// The same boxes as high as the row: what a mention or a link has.
pub fn rows_of_letters<T>(
    layout: &Layout,
    ranges: &[(Range<usize>, T)],
) -> Vec<(usize, Bounds<Pixels>)> {
    rows_within(layout, ranges, px(0.))
}

/// The fill behind code among words, with the layout drawn at `origin`: a box a row for each of
/// `ranges`, as a mention's.
pub fn code_quads(
    layout: &Layout,
    ranges: Vec<Range<usize>>,
    origin: Point<Pixels>,
    color: Hsla,
) -> Vec<PaintQuad> {
    let ranges: Vec<_> = ranges.into_iter().map(|range| (range, ())).collect();
    let rows = rows_of_letters(layout, &ranges).into_iter();
    rows.map(|(_, row)| code_quad(row + origin, color))
        .collect()
}

/// The fill behind the code on one row, from that row's bounds.
pub fn code_quad(row: Bounds<Pixels>, color: Hsla) -> PaintQuad {
    fill(pill_bounds(row), color).corner_radii(px(mention_pills::RADIUS))
}

fn rows_within<T>(
    layout: &Layout,
    ranges: &[(Range<usize>, T)],
    inset: Pixels,
) -> Vec<(usize, Bounds<Pixels>)> {
    let height = layout.line_height;
    let mut boxes: Vec<(usize, Bounds<Pixels>)> = Vec::new();
    for laid in &layout.lines {
        let (from, to) = (laid.start, laid.start + laid.line.len());
        let first = ranges.partition_point(|(range, _)| range.end < from);
        let here = &ranges[first..];
        let here = &here[..here.partition_point(|(range, _)| range.start <= to)];
        if here.is_empty() {
            continue;
        }
        if from == to {
            let is_it = |(range, _): &(Range<usize>, T)| *range == (from..from);
            if let Some(n) = here.iter().position(is_it) {
                let narrow = point(height * 0.4, laid.y + height - inset);
                let at = Bounds::from_corners(point(px(0.), laid.y + inset), narrow);
                boxes.push((first + n, at));
            }
            continue;
        }
        let shaped = &laid.line.unwrapped_layout;
        let glyphs = (shaped.runs.iter().enumerate()).flat_map(|(run, of)| {
            of.glyphs
                .iter()
                .enumerate()
                .map(move |(n, g)| ((run, n), g))
        });
        let mut glyphs = glyphs.peekable();
        let mut breaks = laid.line.wrap_boundaries().iter().peekable();
        let (mut top, mut starts) = (laid.y, px(0.));
        // The range the letter before is in, and on the same row, so in the last box.
        let mut goes_on = None;
        // The range last looked at: the next letter is mostly in that one too, or the one after.
        let mut near = 0;
        while let Some((at, glyph)) = glyphs.next() {
            steps::take(1);
            let left = glyph.position.x;
            if breaks.next_if(|b| (b.run_ix, b.glyph_ix) == at).is_some() {
                (top, starts, goes_on) = (top + height, left, None);
            }
            let right = glyphs.peek().map_or(shaped.width, |(_, g)| g.position.x);
            let letter = from + glyph.index;
            let is_near = here.get(near).is_some_and(|(range, _)| letter < range.end)
                && (near == 0 || here[near - 1].0.end <= letter);
            if !is_near {
                near = here.partition_point(|(range, _)| range.end <= letter);
            }
            let is_in = here
                .get(near)
                .is_some_and(|(range, _)| range.contains(&letter));
            if !is_in {
                goes_on = None;
                continue;
            }
            let right_bottom = point(right - starts, top + height - inset);
            match boxes.last_mut() {
                Some((_, last)) if goes_on == Some(near) => {
                    *last = Bounds::from_corners(last.origin, right_bottom);
                }
                _ => {
                    let left_top = point(left - starts, top + inset);
                    let at = Bounds::from_corners(left_top, right_bottom);
                    boxes.push((first + near, at));
                }
            }
            goes_on = Some(near);
        }
    }
    boxes
}

/// A box behind the whole rows `range` is on, `width` wide, with the layout drawn at
/// `origin`: a code block's while it's written.
pub fn block_quad(
    layout: &Layout,
    range: Range<usize>,
    origin: Point<Pixels>,
    width: Pixels,
    color: Hsla,
) -> PaintQuad {
    let top = layout.position_for(range.start).y;
    let bottom = layout.position_for(range.end).y + layout.line_height;
    fill(
        Bounds::from_corners(origin + point(px(0.), top), origin + point(width, bottom)),
        color,
    )
    .corner_radii(px(BLOCK_RADIUS))
}

/// How round a code block's box is.
pub const BLOCK_RADIUS: f32 = 4.0;

/// Everything a wrapped text's measured size depends on besides the available width:
/// the key for `Window::request_keyed_measured_layout`, so unchanged text is not
/// re-measured (and its row not re-laid-out) every frame.
#[derive(Clone, PartialEq)]
pub struct MeasureKey {
    text: SharedString,
    font: Font,
    metrics: TextMetrics,
    scale: f32,
    max_rows: usize,
}

impl MeasureKey {
    pub fn new(text: SharedString, max_rows: usize, window: &Window) -> MeasureKey {
        MeasureKey {
            text,
            font: window.text_style().font(),
            metrics: TextMetrics::of(window),
            scale: window.scale_factor(),
            max_rows,
        }
    }

    /// The metrics in force when the key was made, for the measure closure to use.
    pub fn metrics(&self) -> TextMetrics {
        self.metrics
    }
}

#[cfg(test)]
mod tests {
    use gpui::{font, hsla};

    use super::*;

    #[test]
    fn colored_spans_get_their_color_and_the_rest_keeps_the_text_color() {
        let (ink, accent) = (hsla(0., 0., 0., 1.), hsla(0.5, 0.5, 0.5, 1.));
        let runs = colored_runs(20, font("Inter"), ink, &[(0..4, accent), (10..15, accent)]);
        let got: Vec<_> = runs.iter().map(|r| (r.len, r.color)).collect();
        assert_eq!(
            got,
            [(4, accent), (6, ink), (5, accent), (5, ink)],
            "every byte once, in order"
        );
        let plain = colored_runs(7, font("Inter"), ink, &[]);
        assert_eq!(
            plain.iter().map(|r| (r.len, r.color)).collect::<Vec<_>>(),
            [(7, ink)]
        );
    }

    #[test]
    fn spans_out_of_order_or_past_the_end_are_left_out() {
        let (ink, accent) = (hsla(0., 0., 0., 1.), hsla(0.5, 0.5, 0.5, 1.));
        let runs = colored_runs(
            10,
            font("Inter"),
            ink,
            &[(6..8, accent), (2..4, accent), (9..12, accent)],
        );
        let got: Vec<_> = runs.iter().map(|r| (r.len, r.color)).collect();
        assert_eq!(got, [(6, ink), (2, accent), (2, ink)]);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), 10);
    }

    /// A word that begins a row has nothing of it on the row above, whatever draws it.
    #[gpui::test]
    fn a_word_that_wraps_leaves_nothing_on_the_row_above(cx: &mut gpui::TestAppContext) {
        let text = "Thermos is washed, list is done. @mira how many apples";
        let word = 33..38;
        assert_eq!(&text[word.clone()], "@mira");
        let cx = cx.add_empty_window();
        cx.update(|window, _| {
            let metrics = TextMetrics {
                font_size: px(14.),
                line_height: px(20.),
            };
            let ink = hsla(0., 0., 0., 1.);
            let runs = colored_runs(text.len(), font("Inter"), ink, &[]);
            let mut began_a_row = 0;
            for width in 60..420 {
                let width = px(width as f32);
                let (lines, height) = lay_out(text.into(), &runs, Some(width), metrics, window);
                let layout = Layout {
                    lines,
                    line_height: metrics.line_height,
                    height,
                };
                let origin = point(px(0.), px(0.));
                let drawn = selection_quads(&layout, word.clone(), origin, width, ink);
                let drawn: Vec<_> = drawn.iter().map(|quad| quad.bounds).collect();
                let letters = rows_of_letters(&layout, &[(word.clone(), ())]);
                let letters: Vec<_> = letters.into_iter().map(|(_, at)| at).collect();
                assert_eq!(drawn.len(), 1, "{width:?}: {drawn:?}");
                assert_eq!(drawn[0].origin, letters[0].origin, "{width:?}");
                assert_eq!((letters.len(), drawn[0].size), (1, letters[0].size));
                began_a_row += usize::from(drawn[0].top() > px(0.) && drawn[0].left() == px(0.));
            }
            assert!(began_a_row > 10, "{began_a_row}");
        });
    }

    #[gpui::test]
    fn many_ranges_have_the_boxes_each_has_by_itself(cx: &mut gpui::TestAppContext) {
        let text = "one two three four five\n\nשלום לכל החברים six\nseven 👩‍👩‍👧 eight";
        let cx = cx.add_empty_window();
        cx.update(|window, _| {
            let metrics = TextMetrics {
                font_size: px(14.),
                line_height: px(20.),
            };
            let runs = colored_runs(text.len(), font("Inter"), hsla(0., 0., 0., 1.), &[]);
            let (lines, height) = lay_out(text.into(), &runs, Some(px(60.)), metrics, window);
            assert!(height > px(4. * 20.), "it's wrapped");
            let layout = Layout {
                lines,
                line_height: metrics.line_height,
                height,
            };
            // Every second word, and the empty line.
            let mut words: Vec<(Range<usize>, ())> = Vec::new();
            let mut at = 0;
            for (n, word) in text.split([' ', '\n']).enumerate() {
                if n % 2 == 0 || word.is_empty() {
                    words.push((at..at + word.len(), ()));
                }
                at += word.len() + 1;
            }
            let each = words.iter().enumerate().flat_map(|(n, word)| {
                let rows = rows_of_words(&layout, std::slice::from_ref(word));
                assert!(!rows.is_empty(), "{:?}", &text[word.0.clone()]);
                rows.into_iter().map(move |(_, at)| (n, at))
            });
            let mut each: Vec<_> = each.collect();
            let mut all = rows_of_words(&layout, &words);
            // Right to left the later ones come first on a row.
            let order = |(n, at): &(usize, Bounds<Pixels>)| (*n, at.top(), at.left());
            each.sort_by(|a, b| order(a).partial_cmp(&order(b)).unwrap());
            all.sort_by(|a, b| order(a).partial_cmp(&order(b)).unwrap());
            assert_eq!(all, each);
        });
    }
}
