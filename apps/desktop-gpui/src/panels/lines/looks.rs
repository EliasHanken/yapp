//! How a line looks: its number, its sign, and its words in their colours.
//!
//! The words are laid out as any text of ours and not cell by cell as a terminal's are: a
//! letter another font has to draw may be a little wider than its place.

use std::rc::Rc;

use gpui::{
    BorderStyle, Bounds, ContentMask, FontWeight, Hsla, IntoElement, Pixels, Point, SharedString,
    Styled as _, TextAlign, TextRun, Window, canvas, fill, font, outline, point, px, size,
};
use yapp_protocol::lines::{Ink, Line, LineMark};
use yapp_terminal::wire::Color;

use super::ROW;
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
/// Letters from here on may be twice as wide as ours.
const WIDE: char = '\u{1100}';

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
}

impl Looks {
    pub(super) fn of(lines: &[Line], t: &Theme, window: &Window) -> Self {
        let cells = Cells::of(TEXT, window);
        let digits = lines.iter().filter_map(|line| line.n).max();
        let digits = digits.map_or(0, |n| n.to_string().len());
        let numbers = match digits {
            0 => px(0.0),
            n => cells.width * n as f32 + px(AFTER_NUMBER),
        };
        let signs = match lines.iter().any(|line| line.mark.is_some()) {
            true => px(SIGN),
            false => px(0.0),
        };
        let columns = |line: &Line| -> usize {
            let chars = line.text.iter().flat_map(|run| run.text.chars());
            chars.map(|c| if c < WIDE { 1 } else { 2 }).sum()
        };
        let longest = lines.iter().map(columns).max().unwrap_or(0);
        Looks {
            theme: *t,
            inks: inks(t),
            cells,
            numbers,
            signs,
            width: px(EDGE * 2.0) + numbers + signs + cells.width * longest as f32,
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
                    let bold = run.ink == Some(Ink::Strong);
                    (run.text, self.ink(run.ink), bold)
                });
                window.with_content_mask(Some(ContentMask { bounds: words }), |window| {
                    self.write(runs, point(at.left() + before, row.top()), window, cx);
                });
                if cut.lit {
                    window.paint_quad(outline(row, c.focus_ring, BorderStyle::Solid));
                }
            },
        )
        .size_full()
    }

    /// Writes `runs` after one another, each with its colour and whether it's bold.
    fn write(
        &self,
        runs: impl IntoIterator<Item = (String, Hsla, bool)>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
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
        let line = system.shape_line(SharedString::from(text), self.cells.text, &looks, None);
        if let Err(e) = line.paint(at, px(ROW), TextAlign::Left, None, window, cx) {
            log::debug!("a line on a panel couldn't be drawn: {e}");
        }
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
