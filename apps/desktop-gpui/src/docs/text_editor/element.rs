//! Drawing a page: as high as all of its text, and only what's in view of it shaped.

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, ElementInputHandler, Entity, GlobalElementId,
    Hsla, LayoutId, Pixels, Point, ShapedLine, SharedString, Size, Style, TextAlign, Window, fill,
    point, px, relative, size,
};

use yapp_client_core::format;

use super::TextEditor;
use super::flags::{self, Flag};
use super::moves::follow_drag;
use super::named::NameAt;
use super::shape::{Look, Seen, Shaped};
use super::text::{Count, Part, Place};
use crate::mention_pills::{self, PillColors, pill_bounds};
use crate::rich_text::code_ranges;
use crate::text_layout::{TextMetrics, code_quad, runs_for};
use crate::ui::in_view::has_keys_at;

/// How wide a caret is.
const CARET: f32 = 2.0;

pub(super) struct Text(pub Entity<TextEditor>);

/// What a frame shows, ready to paint.
#[derive(Default)]
pub(super) struct Frame {
    /// Under all of it: behind blocks of code.
    code: Vec<Bounds<Pixels>>,
    /// Behind code among words, a row's letters each.
    code_words: Vec<Bounds<Pixels>>,
    /// Behind the words: what others have selected, and over that what you have.
    boxes: Vec<(Bounds<Pixels>, Hsla)>,
    /// Behind the names of people.
    pills: Vec<(Bounds<Pixels>, Hsla)>,
    /// The same, by whose name it is.
    names: Vec<NameAt>,
    lines: Vec<(Point<Pixels>, Shaped)>,
    placeholder: Option<(Point<Pixels>, ShapedLine, Pixels)>,
    /// Others' carets, and yours if you have the keys and nothing is selected.
    carets: Vec<(Bounds<Pixels>, Hsla)>,
    /// Whose cursor is whose, over everything else.
    flags: Vec<Flag>,
}

impl Frame {
    /// The names that are shown, and where.
    #[cfg(test)]
    pub(super) fn names(&self) -> Vec<(String, Bounds<Pixels>)> {
        self.flags.iter().filter_map(Flag::name).collect()
    }

    /// How many boxes and carets it has.
    #[cfg(test)]
    pub(super) fn counts(&self) -> (usize, usize) {
        (self.code.len() + self.boxes.len(), self.carets.len())
    }
}

impl Element for Text {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // Here the text's own style is in force, and not where it's measured.
        let look = Look {
            font: window.text_style().font(),
            metrics: TextMetrics::of(window),
        };
        self.0.update(cx, |editor, _| editor.set_look(look));
        let editor = self.0.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let height = editor.update(cx, |editor, _| {
                editor.settle(width.unwrap_or(editor.width), window);
                editor.top(usize::MAX)
            });
            Size {
                width: width.unwrap_or_default(),
                height,
            }
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let (mut frame, caret, reveal) =
            (self.0).update(cx, |editor, _| editor.lay_out_view(bounds, window));
        #[cfg(test)]
        self.0.update(cx, |editor, _| {
            let names = frame.flags.iter().filter_map(Flag::name);
            editor.flags_at = names.map(|(_, at)| at).collect();
        });
        flags::can_be_pressed(&mut frame.flags, window);
        if let Some(caret) = caret {
            has_keys_at(caret, window, cx);
            if reveal {
                window.request_autoscroll(caret);
            }
        }
        frame
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.0.read(cx).focus_handle.clone();
        follow_drag(&self.0, window);
        let input = ElementInputHandler::new(bounds, self.0.clone());
        window.handle_input(&focus, input, cx);
        let left = TextAlign::Left;
        let rich = self.0.read(cx).colors().1;
        for bounds in frame.code.drain(..) {
            window.paint_quad(fill(bounds, rich.block_fill));
        }
        for row in frame.code_words.drain(..) {
            window.paint_quad(code_quad(row, rich.code_fill));
        }
        for (bounds, color) in frame.pills.drain(..) {
            window.paint_quad(fill(bounds, color).corner_radii(px(mention_pills::RADIUS)));
        }
        for (bounds, color) in frame.boxes.drain(..) {
            window.paint_quad(fill(bounds, color));
        }
        for (at, shaped) in frame.lines.drain(..) {
            let _ = shaped.line.paint(at, shaped.row, left, None, window, cx);
        }
        if let Some((at, line, row)) = frame.placeholder.take() {
            let _ = line.paint(at, row, left, None, window, cx);
        }
        for (bounds, color) in frame.carets.drain(..) {
            window.paint_quad(fill(bounds, color));
        }
        flags::paint(&self.0, std::mem::take(&mut frame.flags), window, cx);
    }
}

impl TextEditor {
    /// Bring `at` into view without the caret, a third of the way down.
    pub(super) fn scroll_to(&mut self, at: Place, window: &mut Window) {
        let Some((origin, view)) = self.seen.as_ref().map(|s| (s.bounds.origin, s.view)) else {
            return;
        };
        let Some(row) = self.shape(at.paragraph, window) else {
            return;
        };
        let now = origin.y + self.top(at.paragraph) + row.caret(at.byte, false).y;
        let scrolled = self.scroll.offset();
        let furthest = -self.scroll.max_offset().y.abs();
        let y = scrolled.y + view.top() + view.size.height / 3. - now;
        self.held = None;
        (self.scroll).set_offset(point(scrolled.x, y.max(furthest).min(px(0.))));
    }

    fn set_look(&mut self, look: Look) {
        if self.look.as_ref() != Some(&look) {
            if self.look.is_some() {
                self.hold();
            }
            self.look = Some(look);
            self.text.forget_heights();
        }
    }

    /// Shape what's in view of a text drawn at `bounds`. Also where the caret is in the
    /// window if this has the keys, and whether to bring it into view.
    ///
    /// What's shaped the first time may be higher or lower than was guessed. The page is then
    /// scrolled by as much, so that nothing but what's above the view moves.
    fn lay_out_view(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) -> (Frame, Option<Bounds<Pixels>>, bool) {
        self.settle(bounds.size.width, window);
        let view = window
            .content_mask()
            .bounds
            .intersect(&bounds_below(bounds));
        let scrolled = self.scroll.offset();
        let has_keys = self.focus_handle.is_focused(window);
        // How far from where it was put this is drawn, until the page has scrolled there.
        let mut shift = px(0.);
        if let Some(held) = self.held.take() {
            let now = self.top(self.text.place(Count::Chars, held.at).paragraph);
            let furthest = -self.scroll.max_offset().y.abs();
            let offset = held.offset - (now - held.top);
            shift = offset.max(furthest).min(px(0.)) - scrolled.y;
        }
        let mut guessed_wrong = false;
        let mut shaped_ones: Vec<(usize, Pixels, Shaped)> = Vec::new();
        let (mut y, mut first) = (px(0.), None);
        for ix in 0..self.text.paragraphs().len() {
            let height = px(self.text.paragraphs()[ix].height.px());
            let top = bounds.top() + shift + y;
            if top > view.bottom() {
                break;
            }
            if top + height >= view.top()
                && let Some(shaped) = self.shape(ix, window)
            {
                let wrong_by = shaped.height() - height;
                guessed_wrong |= wrong_by != px(0.);
                if top < view.top() {
                    shift -= wrong_by;
                } else if first.is_none() {
                    first = Some(ix);
                }
                let height = shaped.height();
                shaped_ones.push((ix, y, shaped));
                y += height;
            } else {
                y += height;
            }
        }
        if shift != px(0.) {
            let to = point(scrolled.x, scrolled.y + shift);
            self.scroll.set_offset(to);
        }
        let origin = point(bounds.left(), bounds.top() + shift);
        let first = first.or(shaped_ones.first().map(|(ix, ..)| *ix));
        self.seen = Some(Seen {
            bounds: Bounds::new(origin, bounds.size),
            view,
            first: first.unwrap_or(0),
        });
        let caret = self.selection.caret;
        let caret = has_keys.then(|| {
            // In view it's shaped already, which is slow for a very long one.
            let mut shaped_ones = shaped_ones.iter();
            let seen = shaped_ones.find(|(ix, ..)| *ix == caret.paragraph);
            let (at, row) = match seen {
                Some((.., s)) => (s.caret(caret.byte, self.ends_row), s.row),
                None => {
                    let s = self.shape(caret.paragraph, window)?;
                    (s.caret(caret.byte, self.ends_row), s.row)
                }
            };
            let at = origin + point(at.x, self.top(caret.paragraph) + at.y);
            Some(Bounds::new(at, size(px(CARET), row)))
        });
        let caret = caret.flatten();
        let reveal = std::mem::take(&mut self.reveal) && has_keys;
        if guessed_wrong || shift != px(0.) {
            // The text is higher or lower than it was laid out: once more, with what's known.
            self.reveal = reveal;
            window.on_next_frame(|window, _| window.refresh());
        }
        let mut frame = self.frame(shaped_ones, origin, bounds.size.width, caret, window);
        self.names_are_at(std::mem::take(&mut frame.names), window);
        (frame, caret, reveal)
    }

    pub(super) fn frame(
        &self,
        shaped_ones: Vec<(usize, Pixels, Shaped)>,
        origin: Point<Pixels>,
        width: Pixels,
        caret: Option<Bounds<Pixels>>,
        window: &mut Window,
    ) -> Frame {
        let colors = self.colors().0;
        let mut frame = Frame::default();
        let place = |at| self.text.place(Count::Chars, at);
        let others = self.others.iter();
        let others: Vec<_> = others
            .map(|o| {
                (
                    place(o.anchor.min(o.cursor))..place(o.anchor.max(o.cursor)),
                    place(o.cursor),
                    o,
                )
            })
            .collect();
        let selected = self.selection.range();
        let theirs = others
            .iter()
            .map(|(range, _, other)| (range, other.color.opacity(0.25)));
        let tinted = self.tinted();
        let tinted = tinted.iter().map(|(range, color)| (range, *color));
        let ranges: Vec<_> = (tinted.chain(theirs))
            .chain([(&selected, colors.selection)])
            .collect();
        for (ix, y, shaped) in &shaped_ones {
            let at = origin + point(px(0.), *y);
            if self.text.paragraphs()[*ix].part != Part::Words {
                let all = Bounds::new(at, size(width, shaped.height()));
                frame.code.push(all);
            }
            let paragraph = &self.text.paragraphs()[*ix];
            if paragraph.part == Part::Words {
                let code = code_ranges(&format::page_segments(&paragraph.text)).into_iter();
                let rows = code.flat_map(|range| shaped.letters(range));
                frame.code_words.extend(rows.map(|row| row + at));
            }
            for named in self.named_in(paragraph) {
                let name = SharedString::from(paragraph.text[named.range.clone()].to_owned());
                let fill = PillColors::of(named.named, &self.theme).fill;
                for row in shaped.letters(named.range) {
                    let pill = pill_bounds(row + point(px(0.), *y));
                    frame.pills.push((pill + origin, fill));
                    frame.names.push((name.clone(), pill));
                }
            }
            let len = shaped.line.len();
            let (start, end) = (Place::new(*ix, 0), Place::new(*ix, len));
            for (range, color) in &ranges {
                if range.is_empty() || range.start > end || range.end < start {
                    continue;
                }
                let from = if range.start > start {
                    range.start.byte
                } else {
                    0
                };
                let goes_on = range.end > end;
                let to = if goes_on { len } else { range.end.byte };
                let boxes = shaped.boxes(from..to, goes_on, width);
                let boxes = boxes.into_iter().map(|b| (b + at, *color));
                frame.boxes.extend(boxes);
            }
            for (_, cursor, other) in others.iter().filter(|(_, c, _)| c.paragraph == *ix) {
                let there = at + shaped.caret(cursor.byte, false);
                let caret = Bounds::new(there, size(px(CARET), shaped.row));
                frame.carets.push((caret, other.color));
                frame.flags.push(self.flag(other, caret, window));
            }
        }
        let view = self.seen.as_ref().map(|seen| seen.view);
        flags::arrange(
            &mut frame.flags,
            Bounds::new(origin, size(width, px(0.))),
            view,
            caret,
        );
        if self.selection.is_empty()
            && let Some(caret) = caret
        {
            frame.carets.push((caret, colors.cursor));
        }
        if self.text.is_empty()
            && let Some(look) = &self.look
        {
            let words = self.placeholder.clone();
            let runs = runs_for(words.len(), look.font.clone(), colors.placeholder, None);
            let line =
                (window.text_system()).shape_line(words, look.metrics.font_size, &runs, None);
            frame.placeholder = Some((origin, line, look.metrics.line_height));
        }
        frame.lines = (shaped_ones.into_iter())
            .map(|(_, y, shaped)| (origin + point(px(0.), y), shaped))
            .collect();
        frame
    }
}

/// `bounds`, as far up and down as there is: a text that's drawn a little higher or lower than
/// it was laid out is seen there too.
fn bounds_below(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let far = px(1.0e6);
    Bounds::from_corners(
        point(bounds.left(), bounds.top() - far),
        point(bounds.right(), bounds.bottom() + far),
    )
}
