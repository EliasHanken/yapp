//! How a line looks: its number, its sign, and its words in their colours.
//!
//! The words are laid out as any text of ours and not cell by cell as a terminal's are: a
//! letter another font has to draw may be wider than its place. So how far a line goes is
//! measured, and a line that goes on past an edge says so there.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, BorderStyle, Bounds, ContentMask, FontWeight, Hsla, IntoElement, Pixels, Point,
    ShapedLine, SharedString, Styled as _, TextAlign, TextRun, Window, canvas, fill, font, outline,
    point, px, size,
};
use yapp_protocol::lines::{Ink, Line, LineMark, Run};
use yapp_terminal::wire::Color;

use super::{GOES_ON, ROW};
use crate::rich_text::MONO;
use crate::terminal_grid::{Cells, named};
use crate::theme::Theme;
use crate::theme::contrast::{Need, legible_on, over};

pub(super) const TEXT: f32 = 12.0;
/// Before everything, and after the numbers.
const EDGE: f32 = 12.0;
const AFTER_NUMBER: f32 = 9.0;
/// A mark's sign and the room round it.
const SIGN: f32 = 17.0;
/// Words that go less than this past a place don't go past it.
const ROUNDING: Pixels = px(1.0);

/// What the text stands on: a step off the page.
pub(super) fn ground(t: &Theme) -> Hsla {
    t.colors.sidebar
}

/// What's behind a line with this mark; none is the [`ground`].
fn behind(mark: LineMark, t: &Theme) -> Option<Hsla> {
    let c = t.colors;
    Some(match mark {
        LineMark::Added => c.success.opacity(0.13),
        LineMark::Removed | LineMark::Bad => c.danger.opacity(0.12),
        LineMark::Here => c.warning.opacity(0.17),
        LineMark::Fine | LineMark::Unknown => return None,
    })
}

/// A mark's sign, never only a colour, and what it's drawn in.
fn sign(mark: LineMark) -> Option<(&'static str, Ink)> {
    Some(match mark {
        LineMark::Here => ("▸", Ink::Yellow),
        LineMark::Added => ("+", Ink::Green),
        LineMark::Removed => ("−", Ink::Red),
        LineMark::Bad => ("!", Ink::Red),
        LineMark::Fine => ("✓", Ink::Green),
        LineMark::Unknown => return None,
    })
}

const INKS: [Ink; 8] = [
    Ink::Soft,
    Ink::Strong,
    Ink::Red,
    Ink::Green,
    Ink::Yellow,
    Ink::Blue,
    Ink::Purple,
    Ink::Teal,
];

/// Each of the [`INKS`] as it can be read on every ground a line may have.
fn inks(t: &Theme) -> [Hsla; 8] {
    let ground = ground(t);
    let marks = [LineMark::Added, LineMark::Removed, LineMark::Here];
    let tinted = marks.into_iter().filter_map(|mark| behind(mark, t));
    let grounds: Vec<Hsla> = (tinted.chain([t.colors.selection]))
        .map(|tint| over(tint, ground).into())
        .chain([ground])
        .collect();
    INKS.map(|ink| {
        // As a terminal numbers them.
        let color = match ink {
            Ink::Strong | Ink::Unknown => return t.colors.text,
            Ink::Soft => t.colors.muted,
            Ink::Red => named(Color::Index(1)),
            Ink::Green => named(Color::Index(2)),
            Ink::Yellow => named(Color::Index(3)),
            Ink::Blue => named(Color::Index(4)),
            Ink::Purple => named(Color::Index(5)),
            Ink::Teal => named(Color::Index(6)),
        };
        legible_on(t, color, &grounds, Need::Words)
    })
}

/// What's true of a line only now.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cut {
    pub marked: bool,
    /// The keys are on it.
    pub lit: bool,
}

/// What all lines of a sheet are drawn with.
pub(super) struct Looks {
    theme: Theme,
    inks: [Hsla; 8],
    cells: Cells,
    /// How wide the numbers are, and the signs; nothing if no line has one.
    numbers: Pixels,
    signs: Pixels,
    /// The longest line with all that's before it.
    pub width: Pixels,
    drawn: Rc<Cell<Pixels>>,
}

/// Words of one colour, and whether they're bold.
type Inked = (String, Hsla, bool);

/// What's measured of a sheet's lines: once as they come, and never with a draw, as a log that's
/// followed may hold thousands. How wide the words are is only known in part. Letters of other
/// fonts are measured as their lines are drawn and never all at once: a page can be full of ones
/// that a font has to be looked for.
#[derive(Clone, Default)]
pub(super) struct Measured {
    /// In the highest number, or none.
    digits: usize,
    /// A line has one.
    marks: bool,
    /// In the longest line that has only letters as wide as ours.
    letters: usize,
    /// The longest line that was drawn.
    drawn: Rc<Cell<Pixels>>,
}

impl Measured {
    /// It says `lines` now. What was drawn still counts, or who reads the end of a long line
    /// would jump back when a new page comes.
    pub(super) fn now(self, lines: &[Line]) -> Self {
        let letters = |line: &Line| {
            let mut runs = line.text.iter();
            runs.try_fold(0, |n, run| {
                run.text.is_ascii().then_some(n + run.text.len())
            })
        };
        let highest = lines.iter().filter_map(|line| line.n).max();
        Measured {
            digits: highest.map_or(0, |n| n.to_string().len()),
            marks: lines.iter().any(|line| line.mark.is_some()),
            letters: lines.iter().filter_map(letters).max().unwrap_or(0),
            ..self
        }
    }
}

fn is_bold(run: &Run) -> bool {
    run.ink == Some(Ink::Strong)
}

/// `runs` after one another on one line.
fn shaped(runs: impl IntoIterator<Item = Inked>, size: Pixels, window: &Window) -> ShapedLine {
    let mut text = String::new();
    let mut looks = Vec::new();
    for (words, color, bold) in runs {
        let mut font = font(MONO);
        if bold {
            font.weight = FontWeight::BOLD;
        }
        looks.push(TextRun {
            len: words.len(),
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        text.push_str(&words);
    }
    let system = window.text_system();
    system.shape_line(SharedString::from(text), size, &looks, None)
}

impl Looks {
    pub(super) fn of(lines: &Measured, t: &Theme, window: &Window) -> Self {
        let cells = Cells::of(TEXT, window);
        let numbers = match lines.digits {
            0 => px(0.0),
            n => cells.width * n as f32 + px(AFTER_NUMBER),
        };
        let signs = match lines.marks {
            true => px(SIGN),
            false => px(0.0),
        };
        let longest = (lines.drawn.get()).max(cells.width * lines.letters as f32);
        Looks {
            theme: *t,
            inks: inks(t),
            cells,
            numbers,
            signs,
            width: px(EDGE * 2.0) + numbers + signs + longest,
            drawn: lines.drawn.clone(),
        }
    }

    /// With room for signs already: the first line with a mark moves none of those before it.
    pub(super) fn that_grow(mut self) -> Self {
        self.width += px(SIGN) - self.signs;
        self.signs = px(SIGN);
        self
    }

    fn ink(&self, ink: Option<Ink>) -> Hsla {
        let at = ink.and_then(|ink| INKS.iter().position(|one| *one == ink));
        at.map_or(self.theme.colors.text, |at| self.inks[at])
    }

    /// `line` over the whole row it's in.
    pub(super) fn draw(self: Rc<Self>, line: Line, cut: Cut) -> impl IntoElement + use<> {
        canvas(
            |_, _, _| {},
            move |at, _, window, cx| {
                let view = window.content_mask().bounds;
                let row = Bounds {
                    origin: point(view.left(), at.top()),
                    size: size(view.size.width, px(ROW)),
                };
                let c = self.theme.colors;
                let behind = match cut.marked {
                    true => Some(c.selection),
                    false => line.mark.and_then(|mark| behind(mark, &self.theme)),
                };
                if let Some(behind) = behind {
                    window.paint_quad(fill(row, behind));
                }
                // The number and the sign stay when the words go to the side.
                let numbers = row.left() + px(EDGE);
                if let Some(n) = line.n {
                    let n = n.to_string();
                    let ends = numbers + self.numbers - px(AFTER_NUMBER);
                    let from = ends - self.cells.width * n.len() as f32;
                    let number = [(n, self.ink(Some(Ink::Soft)), false)];
                    self.write(number, point(from, row.top()), window, cx);
                }
                if let Some((sign, ink)) = line.mark.and_then(sign) {
                    let from = point(numbers + self.numbers, row.top());
                    self.write([(sign.into(), self.ink(Some(ink)), true)], from, window, cx);
                }
                let before = px(EDGE) + self.numbers + self.signs;
                let mut words = row;
                words.origin.x += before;
                words.size.width -= before;
                let runs = line.text.into_iter().map(|run| {
                    let bold = is_bold(&run);
                    (run.text, self.ink(run.ink), bold)
                });
                window.with_content_mask(Some(ContentMask { bounds: words }), |window| {
                    let from = at.left() + before;
                    let ends = from + self.write(runs, point(from, row.top()), window, cx);
                    self.was_drawn(ends - from, window, cx);
                    let ground = over(behind.unwrap_or_default(), ground(&self.theme));
                    self.goes_on(from..ends, words, ground.into(), window, cx);
                });
                if cut.lit {
                    window.paint_quad(outline(row, c.focus_ring, BorderStyle::Solid));
                }
            },
        )
        .size_full()
    }

    /// The box has to scroll to the end of words this wide: from the next frame on, as this
    /// one is laid out.
    fn was_drawn(&self, words: Pixels, window: &mut Window, cx: &mut App) {
        if words <= self.drawn.get() {
            return;
        }
        self.drawn.set(words);
        let needs = px(EDGE * 2.0) + self.numbers + self.signs + words;
        if needs - self.width >= ROUNDING {
            let view = window.current_view();
            window.defer(cx, move |_, cx| cx.notify(view));
        }
    }

    /// Says at an edge of `seen` that a line whose words are at `words` goes on past it, on
    /// `ground` of its own, so that it can't be taken for one of the words.
    fn goes_on(
        &self,
        words: Range<Pixels>,
        seen: Bounds<Pixels>,
        ground: Hsla,
        window: &mut Window,
        cx: &mut App,
    ) {
        if words.is_empty() {
            return;
        }
        let left = (seen.left() - words.start >= ROUNDING).then_some((seen.left(), "←"));
        let right = seen.right() - px(GOES_ON);
        let right = (words.end - seen.right() >= ROUNDING).then_some((right, "→"));
        for (from, sign) in left.into_iter().chain(right) {
            let from = point(from, seen.top());
            window.paint_quad(fill(
                Bounds::new(from, size(px(GOES_ON), seen.size.height)),
                ground,
            ));
            let sign = shaped(
                [(sign.into(), self.ink(Some(Ink::Soft)), true)],
                self.cells.text,
                window,
            );
            let middle = point(from.x + (px(GOES_ON) - sign.width()) / 2.0, from.y);
            paint(&sign, middle, window, cx);
        }
    }

    /// Writes `runs` after one another, and says how wide they are.
    fn write(
        &self,
        runs: impl IntoIterator<Item = Inked>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Pixels {
        let line = shaped(runs, self.cells.text, window);
        paint(&line, at, window, cx);
        line.width()
    }
}

fn paint(line: &ShapedLine, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    if let Err(e) = line.paint(at, px(ROW), TextAlign::Left, None, window, cx) {
        log::debug!("a line on a panel couldn't be drawn: {e}");
    }
}

#[cfg(test)]
mod tests {
    use gpui::Rgba;

    use super::*;
    use crate::theme::contrast::ratio;

    /// A bot can't choose a colour nobody can read, whatever the line is marked as.
    #[test]
    fn every_ink_can_be_read_on_every_ground() {
        for dark in [true, false] {
            let t = Theme::load(dark);
            let ground = ground(&t);
            let marks = [LineMark::Added, LineMark::Bad, LineMark::Here];
            let tints = marks.into_iter().filter_map(|mark| behind(mark, &t));
            let grounds: Vec<Rgba> = (tints.chain([t.colors.selection]))
                .map(|tint| over(tint, ground))
                .chain([Rgba::from(ground)])
                .collect();
            for (ink, color) in INKS.iter().zip(inks(&t)) {
                for on in &grounds {
                    let reads = ratio(color.into(), *on);
                    assert!(reads >= 4.5, "{ink:?} in dark {dark}: {reads}");
                }
            }
        }
    }

    #[test]
    fn every_mark_a_bot_may_send_has_a_sign() {
        for word in LineMark::WORDS {
            let mark: LineMark = serde_json::from_value((*word).into()).expect("a mark");
            assert!(sign(mark).is_some(), "{word}");
        }
    }
}
