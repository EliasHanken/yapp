//! The sheet that an agent's work is drawn on: each part puts down where its things are, in points
//! from the work's corner, and what can be pressed or read there. What moves in many ways at once
//! can't be laid out in rows and columns.

use gpui::{
    AnyElement, App, Bounds, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, PathBuilder, Pixels, Point, SharedString, Styled as _, TextRun, Window,
    canvas, div, point, px, white,
};

use super::springs::{Roll, Swap};
use crate::icons::{Icon, icon};
use crate::theme::{Theme, ThemeColors};

pub(super) fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub(super) fn part(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// A place on the sheet.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub(super) const fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}

impl R {
    pub fn end(self) -> f32 {
        self.x + self.w
    }

    pub fn foot(self) -> f32 {
        self.y + self.h
    }

    pub fn less(self, by: f32) -> R {
        let (w, h) = (self.w - 2.0 * by, self.h - 2.0 * by);
        r(self.x + by, self.y + by, w, h)
    }

    pub fn to(self, other: R, t: f32) -> R {
        r(
            mix(self.x, other.x, t),
            mix(self.y, other.y, t),
            mix(self.w, other.w, t),
            mix(self.h, other.h, t),
        )
    }
}

/// Letters: how large, how high a line is, how heavy.
#[derive(Clone, Copy)]
pub(super) struct Type(pub f32, pub f32, pub f32);

pub(super) const BODY: Type = Type(15.0, 22.0, 400.0);
pub(super) const BOLD: Type = Type(15.0, 22.0, 620.0);
pub(super) const SMALL: Type = Type(13.0, 20.0, 400.0);
pub(super) const LABEL: Type = Type(14.0, 20.0, 400.0);
pub(super) const LABEL_BOLD: Type = Type(14.0, 20.0, 600.0);
pub(super) const HEAD: Type = Type(18.0, 24.0, 640.0);

fn run(words: &str, kind: Type, window: &Window) -> TextRun {
    let mut font = window.text_style().font();
    font.weight = FontWeight(kind.2);
    TextRun {
        len: words.len(),
        font,
        color: white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// How wide the words are on one line.
pub(super) fn wide(words: &str, kind: Type, window: &Window) -> f32 {
    let words = words.replace('\n', " ");
    let runs = [run(&words, kind, window)];
    let text = window.text_system();
    let line = text.shape_line(words.into(), px(kind.0), &runs, None);
    line.width().into()
}

/// How high they are in lines of `width`.
pub(super) fn tall(words: &str, kind: Type, width: f32, window: &Window) -> f32 {
    let runs = [run(words, kind, window)];
    let (text, words) = (window.text_system(), words.to_owned().into());
    let lines = text.shape_text(words, px(kind.0), &runs, Some(px(width)), None);
    let high = |line: &gpui::WrappedLine| f32::from(line.size(px(kind.1)).height);
    lines.map_or(kind.1, |lines| lines.iter().map(high).sum())
}

/// A line drawn by hand.
pub(super) struct Line {
    pub to: Vec<[f32; 2]>,
    pub wide: f32,
    pub color: Hsla,
    pub dashed: bool,
}

fn at(from: Point<Pixels>, [x, y]: [f32; 2]) -> Point<Pixels> {
    from + point(px(x), px(y))
}

impl Line {
    fn paint(&self, from: Point<Pixels>, window: &mut Window) {
        let mut path = PathBuilder::stroke(px(self.wide));
        if self.dashed {
            path = path.dash_array(&[px(3.0), px(5.0)]);
        }
        let Some((first, rest)) = self.to.split_first() else {
            return;
        };
        path.move_to(at(from, *first));
        rest.iter().for_each(|p| path.line_to(at(from, *p)));
        if let Ok(path) = path.build() {
            window.paint_path(path, self.color);
        }
    }
}

/// What one moment shows.
pub(super) struct Out {
    pub things: Vec<AnyElement>,
    pub t: Theme,
    /// What's behind all of it.
    pub ground: Hsla,
    /// Where the things that move are, for the check that none of them jumps.
    #[cfg(test)]
    pub marks: Vec<(String, [f32; 2])>,
}

impl Out {
    pub fn new(t: Theme, ground: Hsla) -> Out {
        Out {
            things: Vec::new(),
            t,
            ground,
            #[cfg(test)]
            marks: Vec::new(),
        }
    }

    pub fn colors(&self) -> ThemeColors {
        self.t.colors
    }

    pub fn add(&mut self, thing: impl IntoElement) {
        self.things.push(thing.into_any_element());
    }

    pub fn place(at: R) -> Div {
        let d = div().absolute().left(px(at.x)).top(px(at.y));
        d.w(px(at.w.max(0.0))).h(px(at.h.max(0.0)))
    }

    /// A box with round corners.
    pub fn box_(&mut self, at: R, round: f32, color: Hsla) {
        if color.a > 0.002 {
            let round = px(round.min(at.h / 2.0).max(0.0));
            self.add(Self::place(at).rounded(round).bg(color));
        }
    }

    pub fn edge(&mut self, at: R, round: f32, color: Hsla) {
        if color.a > 0.002 {
            let round = px(round.min(at.h / 2.0).max(0.0));
            let edge = Self::place(at).rounded(round).border_1();
            self.add(edge.border_color(color));
        }
    }

    /// Words on one line no wider than `most`, cut with an ellipsis; `y` is the top of the line.
    pub fn text(&mut self, [x, y]: [f32; 2], most: f32, words: &str, kind: Type, color: Hsla) {
        if color.a > 0.003 && most > 4.0 {
            let d = div().absolute().left(px(x)).top(px(y)).max_w(px(most));
            let d = d.whitespace_nowrap().truncate();
            self.add(letters(d, kind, color).child(words.to_owned()));
        }
    }

    /// Words in the middle of a place.
    pub fn text_in(&mut self, at: R, words: &str, kind: Type, color: Hsla) {
        if color.a > 0.003 {
            let y = at.y + (at.h - kind.1) / 2.0;
            let d = Self::place(r(at.x - 100.0, y, at.w + 200.0, kind.1));
            let d = d.whitespace_nowrap().text_center();
            self.add(letters(d, kind, color).child(words.to_owned()));
        }
    }

    /// Words in as many lines as they need.
    pub fn lines(&mut self, [x, y]: [f32; 2], width: f32, words: &str, kind: Type, color: Hsla) {
        if color.a > 0.003 {
            let d = div().absolute().left(px(x)).top(px(y)).w(px(width));
            self.add(letters(d, kind, color).child(words.to_owned()));
        }
    }

    pub fn swap(&mut self, [x, y]: [f32; 2], most: f32, words: &Swap, kind: Type, color: Hsla) {
        for (words, seen, down) in words.seen() {
            self.text([x, y + down], most, words, kind, color.opacity(seen));
        }
    }

    /// Rolling digits; gives how wide they are.
    pub fn roll(&mut self, [x, y]: [f32; 2], count: &Roll, kind: Type, color: Hsla) -> f32 {
        let (one, high) = (kind.0 * 0.635, kind.1);
        if color.a < 0.004 {
            return one * count.wide();
        }
        let mut left = x;
        for (turn, wide) in count.seen() {
            let (low, on) = (turn.floor(), turn.fract());
            let color = color.opacity(wide);
            let mut wheel = Self::place(r(left, y, one * wide, high)).overflow_hidden();
            for (digit, down) in [(low, -on * high), (low + 1.0, (1.0 - on) * high)] {
                if down.abs() < high - 0.01 {
                    let digit = (digit as u32 % 10).to_string();
                    // Gone before it's cut in half.
                    let seen = part(1.3 - 1.9 * down.abs() / high);
                    let place = Self::place(r(0.0, down, one, high)).text_center();
                    wheel = wheel.child(letters(place, kind, color.opacity(seen)).child(digit));
                }
            }
            self.add(wheel);
            left += one * wide;
        }
        left - x
    }

    pub fn icon(&mut self, which: Icon, at: R, color: Hsla) {
        if color.a > 0.003 && at.w > 0.5 {
            self.add(Self::place(at).child(icon(which, at.w, color)));
        }
    }

    pub fn draw(&mut self, what: Vec<Line>) {
        self.paint(move |from, window, _| {
            what.iter().for_each(|line| line.paint(from, window));
        });
    }

    /// Small round dots, not held to whole points: where each is, its radius and how much it's seen.
    pub fn dots(&mut self, spots: impl Iterator<Item = [f32; 4]>, color: Hsla) {
        for [x, y, round, seen] in spots {
            self.box_(
                r(x - round, y - round, 2.0 * round, 2.0 * round),
                round,
                color.opacity(seen),
            );
        }
    }

    /// Drawn by hand; gets where the work's corner is.
    fn paint(&mut self, f: impl FnOnce(Point<Pixels>, &mut Window, &mut App) + 'static) {
        let paint = canvas(
            |_, _, _| {},
            move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| f(b.origin, window, cx),
        );
        self.add(paint.absolute().left_0().top_0().size(px(1.0)));
    }

    /// A place that a screen reader and a test find by its name.
    pub fn named(at: R, id: impl Into<SharedString>) -> gpui::Stateful<Div> {
        let id = id.into();
        let found = id.to_string();
        Self::place(at).id(id).debug_selector(move || found)
    }

    #[cfg(test)]
    pub fn mark(&mut self, name: impl Into<String>, at: [f32; 2]) {
        self.marks.push((name.into(), at));
    }

    #[cfg(not(test))]
    pub fn mark(&mut self, _: impl Into<SharedString>, _: [f32; 2]) {}
}

pub(super) fn letters(d: Div, Type(large, high, heavy): Type, color: Hsla) -> Div {
    let d = d.text_size(px(large)).line_height(px(high));
    d.font_weight(FontWeight(heavy)).text_color(color)
}
