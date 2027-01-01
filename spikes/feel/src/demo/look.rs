//! Colours, letters, small drawings, and the sheet that the pieces draw on: each of them puts
//! down where its things are, and what can be pressed, and knows nothing of the others.

use gpui::prelude::*;
use gpui::*;

use super::act::Act;
use super::motion::{Roll, Swap};
use crate::dots::{self, Ball};

pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn part(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// A place on the window, in px.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}

impl R {
    pub fn end(self) -> f32 {
        self.x + self.w
    }

    pub fn foot(self) -> f32 {
        self.y + self.h
    }

    pub fn middle(self) -> [f32; 2] {
        [self.x + self.w / 2.0, self.y + self.h / 2.0]
    }

    pub fn less(self, by: f32) -> R {
        r(
            self.x + by,
            self.y + by,
            self.w - 2.0 * by,
            self.h - 2.0 * by,
        )
    }

    pub fn to(self, other: R, t: f32) -> R {
        r(
            mix(self.x, other.x, t),
            mix(self.y, other.y, t),
            mix(self.w, other.w, t),
            mix(self.h, other.h, t),
        )
    }

    pub fn meets(self, o: R) -> bool {
        self.x < o.end() && o.x < self.end() && self.y < o.foot() && o.y < self.foot()
    }

    pub fn cut(self, o: R) -> R {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (w, h) = (self.end().min(o.end()) - x, self.foot().min(o.foot()) - y);
        r(x, y, w.max(0.0), h.max(0.0))
    }

    pub fn bounds(self, from: Point<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            from + point(px(self.x), px(self.y)),
            size(px(self.w.max(0.0)), px(self.h.max(0.0))),
        )
    }
}

/// The colours, between dark (0) and light (1).
#[derive(Clone, Copy)]
pub struct Ink {
    pub light: f32,
    pub ground: Hsla,
    pub sheet: Hsla,
    pub raise: Hsla,
    pub raise2: Hsla,
    pub line: Hsla,
    pub chosen: Hsla,
    pub text: Hsla,
    pub soft: Hsla,
    pub dim: Hsla,
    pub act: Hsla,
    pub on: Hsla,
    pub live: Hsla,
    pub new: Hsla,
    pub warn: Hsla,
}

/// Between two colours.
pub fn blend(a: impl Into<Rgba>, b: impl Into<Rgba>, t: f32) -> Hsla {
    let (a, b, t) = (a.into(), b.into(), part(t));
    Rgba {
        r: mix(a.r, b.r, t),
        g: mix(a.g, b.g, t),
        b: mix(a.b, b.b, t),
        a: mix(a.a, b.a, t),
    }
    .into()
}

impl Ink {
    pub fn new(light: f32) -> Ink {
        let of = |dark: u32, bright: u32| blend(rgba(dark), rgba(bright), light);
        Ink {
            light,
            ground: of(0x000000ff, 0xf7f7f8ff),
            sheet: of(0x0b0b0cff, 0xffffffff),
            raise: of(0x1a1a1cff, 0xf1f1f3ff),
            raise2: of(0x29292cff, 0xdfdfe3ff),
            line: of(0xffffff1a, 0x00000017),
            chosen: of(0xffffff1c, 0x00000014),
            text: of(0xf5f5f7ff, 0x0a0a0bff),
            soft: of(0xbcbcc2ff, 0x47474dff),
            dim: of(0x919199ff, 0x67676fff),
            act: of(0xffffffff, 0x000000ff),
            on: of(0x000000ff, 0xffffffff),
            live: of(0x34c77bff, 0x15834aff),
            new: of(0x8a98ffff, 0x4250d6ff),
            warn: of(0xffb84dff, 0xa86400ff),
        }
    }
}

/// Letters: how large, how high a line is, how heavy.
#[derive(Clone, Copy)]
pub struct Type(pub f32, pub f32, pub f32);

pub const BODY: Type = Type(15.0, 22.0, 400.0);
pub const BOLD: Type = Type(15.0, 22.0, 620.0);
pub const SMALL: Type = Type(13.0, 20.0, 400.0);
pub const LABEL: Type = Type(14.0, 20.0, 400.0);
pub const LABEL_BOLD: Type = Type(14.0, 20.0, 600.0);
pub const HEAD: Type = Type(18.0, 24.0, 640.0);
pub const FIELD: Type = Type(16.0, 24.0, 400.0);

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
pub fn wide(words: &str, kind: Type, window: &Window) -> f32 {
    let runs = [run(words, kind, window)];
    let line = (window.text_system()).shape_line(words.to_owned().into(), px(kind.0), &runs, None);
    line.width().into()
}

/// How high they are in lines of `width`, and where the letter at `at` begins.
pub fn tall(words: &str, kind: Type, width: f32, at: usize, window: &Window) -> (f32, [f32; 2]) {
    let runs = [run(words, kind, window)];
    let high = px(kind.1);
    let lines = (window.text_system())
        .shape_text(
            words.to_owned().into(),
            px(kind.0),
            &runs,
            Some(px(width)),
            None,
        )
        .unwrap_or_default();
    let Some(line) = lines.first() else {
        return (kind.1, [0.0, 0.0]);
    };
    let place = line.position_for_index(at, high).unwrap_or_default();
    (
        line.size(high).height.into(),
        [place.x.into(), place.y.into()],
    )
}

/// Something drawn by hand, in the window's own places.
pub enum Draw {
    Line {
        to: Vec<[f32; 2]>,
        wide: f32,
        color: Hsla,
        dashed: bool,
    },
    /// Small, and not held to whole pixels.
    Dots(Vec<[f32; 4]>, Hsla),
    Icon(&'static str, R, f32, Hsla),
}

fn at(from: Point<Pixels>, [x, y]: [f32; 2]) -> Point<Pixels> {
    from + point(px(x), px(y))
}

fn draw(what: &Draw, from: Point<Pixels>, window: &mut Window, cx: &App) {
    match what {
        Draw::Line {
            to,
            wide,
            color,
            dashed,
        } => {
            let mut path = PathBuilder::stroke(px(*wide));
            if *dashed {
                path = path.dash_array(&[px(3.0), px(5.0)]);
            }
            let Some((first, rest)) = to.split_first() else {
                return;
            };
            path.move_to(at(from, *first));
            rest.iter().for_each(|p| path.line_to(at(from, *p)));
            if let Ok(path) = path.build() {
                window.paint_path(path, *color);
            }
        }
        Draw::Dots(spots, color) => dots::icons(spots, from, *color, window, cx),
        Draw::Icon(name, place, stroke, color) => {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"><path d="{}"/></svg>"##,
                lines(name)
            );
            let key = format!("feel-{name}-{stroke}");
            let still = TransformationMatrix::unit();
            (window.paint_svg(
                place.bounds(from),
                key.into(),
                Some(svg.as_bytes()),
                still,
                *color,
                cx,
            ))
            .ok();
        }
    }
}

/// What one frame shows, and where it can be pressed.
pub struct Out {
    pub things: Vec<AnyElement>,
    pub spots: Vec<(Act, R)>,
    /// Where the things that move are, for the check that none of them jumps.
    pub marks: Vec<(&'static str, usize, [f32; 2])>,
    pub ink: Ink,
    /// What is being pressed, and how far its box has given.
    pub press: (Option<Act>, f32),
    /// What the mouse is over, and how much that shows.
    pub over: (Option<Act>, f32),
    /// Where the keyboard is.
    pub focus: Option<Act>,
    clip: R,
}

impl Out {
    pub fn new(ink: Ink, all: R) -> Out {
        Out {
            things: vec![],
            spots: vec![],
            marks: vec![],
            ink,
            press: (None, 0.0),
            over: (None, 0.0),
            focus: None,
            clip: all,
        }
    }

    pub fn add(&mut self, thing: impl IntoElement) {
        self.things.push(thing.into_any_element());
    }

    fn place(at: R) -> Div {
        let d = div().absolute().left(px(at.x)).top(px(at.y));
        d.w(px(at.w.max(0.0))).h(px(at.h.max(0.0)))
    }

    /// A box with round corners.
    pub fn box_(&mut self, at: R, round: f32, color: Hsla) {
        if self.clip.meets(at) && color.a > 0.002 {
            self.add(
                Self::place(at)
                    .rounded(px(round.min(at.h / 2.0).max(0.0)))
                    .bg(color),
            );
        }
    }

    pub fn edge(&mut self, at: R, round: f32, wide: f32, color: Hsla) {
        if self.clip.meets(at) && color.a > 0.002 {
            let round = px(round.min(at.h / 2.0).max(0.0));
            self.paint(move |from, window, _| {
                let solid = BorderStyle::Solid;
                let clear = transparent_black();
                window.paint_quad(quad(at.bounds(from), round, clear, px(wide), color, solid));
            });
        }
    }

    /// A box that floats over the rest.
    pub fn floating(&mut self, at: R, round: f32, color: Hsla, strong: f32) {
        let shade = BoxShadow::new(
            px(0.0),
            px(14.0),
            black().opacity(mix(0.42, 0.14, self.ink.light) * strong),
        );
        let d = Self::place(at).rounded(px(round.min(at.h / 2.0).max(0.0)));
        self.add(d.bg(color).shadow(vec![shade.blur_radius(px(38.0))]));
    }

    /// Words on one line; `y` is the top of the line.
    pub fn text(&mut self, x: f32, y: f32, words: &str, kind: Type, color: Hsla) {
        if color.a > 0.003 && y < self.clip.foot() && y + kind.1 > self.clip.y {
            let d = div().absolute().left(px(x)).top(px(y)).whitespace_nowrap();
            self.add(letters(d, kind, color).child(words.to_owned()));
        }
    }

    /// The same, ending at `x`.
    pub fn text_to(&mut self, x: f32, y: f32, words: &str, kind: Type, color: Hsla) {
        if color.a > 0.003 {
            let d = div().absolute().left(px(x - 400.0)).w(px(400.0)).top(px(y));
            let d = d.whitespace_nowrap().text_right();
            self.add(letters(d, kind, color).child(words.to_owned()));
        }
    }

    /// The same, in the middle of a place.
    pub fn text_in(&mut self, at: R, words: &str, kind: Type, color: Hsla) {
        if color.a > 0.003 {
            let y = at.y + (at.h - kind.1) / 2.0;
            let d = div()
                .absolute()
                .left(px(at.x - 100.0))
                .w(px(at.w + 200.0))
                .top(px(y));
            let d = d.whitespace_nowrap().text_center();
            self.add(letters(d, kind, color).child(words.to_owned()));
        }
    }

    /// Words in as many lines as they need.
    pub fn lines(&mut self, x: f32, y: f32, width: f32, words: &str, kind: Type, color: Hsla) {
        if color.a > 0.003 {
            let d = div().absolute().left(px(x)).top(px(y)).w(px(width));
            self.add(letters(d, kind, color).child(words.to_owned()));
        }
    }

    pub fn swap(&mut self, x: f32, y: f32, words: &Swap, kind: Type, color: Hsla) {
        for (words, seen, down) in words.seen() {
            self.text(x, y + down, words, kind, color.opacity(seen));
        }
    }

    pub fn swap_to(&mut self, x: f32, y: f32, words: &Swap, kind: Type, color: Hsla) {
        for (words, seen, down) in words.seen() {
            self.text_to(x, y + down, words, kind, color.opacity(seen));
        }
    }

    /// Rolling digits; gives how wide they are.
    pub fn roll(&mut self, x: f32, y: f32, count: &Roll, kind: Type, color: Hsla) -> f32 {
        let (one, high) = (kind.0 * 0.635, kind.1);
        if color.a < 0.004 {
            return one * count.wide();
        }
        let mut left = x;
        for (turn, wide) in count.seen() {
            let (low, on) = (turn.floor(), turn.fract());
            let color = color.opacity(wide);
            self.clip(r(left, y, one * wide, high), |out| {
                for (digit, down) in [(low, -on * high), (low + 1.0, (1.0 - on) * high)] {
                    if down.abs() < high - 0.01 {
                        let digit = (digit as u32 % 10).to_string();
                        // Gone before it's cut in half.
                        let seen = part(1.3 - 1.9 * down.abs() / high);
                        let place = r(left, y + down, one, high);
                        out.text_in(place, &digit, kind, color.opacity(seen));
                    }
                }
            });
            left += one * wide;
        }
        left - x
    }

    pub fn icon(&mut self, name: &'static str, at: R, color: Hsla) {
        self.icon_of(name, at, 1.6, color);
    }

    pub fn icon_of(&mut self, name: &'static str, at: R, stroke: f32, color: Hsla) {
        if color.a > 0.003 && self.clip.meets(at) {
            self.draw(vec![Draw::Icon(name, at, stroke, color)]);
        }
    }

    pub fn draw(&mut self, what: Vec<Draw>) {
        self.paint(move |from, window, cx| {
            what.iter().for_each(|what| draw(what, from, window, cx));
        });
    }

    /// Drawn by hand; gets where the window's corner is.
    pub fn paint(&mut self, f: impl FnOnce(Point<Pixels>, &mut Window, &mut App) + 'static) {
        let paint = canvas(
            |_, _, _| {},
            move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| f(b.origin, window, cx),
        );
        self.add(paint.absolute().left_0().top_0().size(px(1.0)));
    }

    /// What `f` puts down is only seen inside `at`.
    pub fn clip(&mut self, at: R, f: impl FnOnce(&mut Out)) {
        let (before, outer) = (std::mem::take(&mut self.things), self.clip);
        self.clip = at.cut(outer);
        f(self);
        self.clip = outer;
        let inner = std::mem::replace(&mut self.things, before);
        let back = div()
            .absolute()
            .left(px(-at.x))
            .top(px(-at.y))
            .size(px(1.0));
        self.add(
            Self::place(at)
                .overflow_hidden()
                .child(back.children(inner)),
        );
    }

    /// A place that can be pressed. It counts only where it's seen.
    pub fn spot(&mut self, act: Act, at: R) {
        let seen = at.cut(self.clip);
        if seen.w > 4.0 && seen.h > 4.0 {
            self.spots.push((act, seen));
        }
    }

    /// A box that gives a little as it's pressed. What's in it stays as it is.
    pub fn button(&mut self, act: Act, at: R, round: f32, color: Hsla) {
        let given = if self.press.0 == Some(act) {
            self.press.1
        } else {
            0.0
        };
        let b = r(
            at.x + given * 1.5,
            at.y + given,
            at.w - given * 3.0,
            at.h - given * 2.0,
        );
        self.box_(b, round, color);
        if self.over.0 == Some(act) {
            self.box_(b, round, self.ink.text.opacity(0.07 * self.over.1));
        }
        if self.focus == Some(act) {
            self.edge(b.less(-3.0), round + 3.0, 2.0, self.ink.new);
        }
        self.spot(act, at);
    }

    /// One of the balls of dots, `side` wide, its middle at `at`.
    pub fn ball(&mut self, ball: &Ball, at: [f32; 2], side: f32, life: f64, seen: f32) {
        if seen > 0.01 && side > 2.0 && self.clip.meets(r(at[0], at[1], 1.0, 1.0).less(-side)) {
            let corner = [at[0] - side / 2.0, at[1] - side / 2.0];
            let spots = ball.spots_at(side, life);
            let moved = spots
                .iter()
                .map(|[x, y, r, l]| [x + corner[0], y + corner[1], *r, *l]);
            self.draw(vec![Draw::Dots(
                moved.collect(),
                self.ink.text.opacity(part(seen)),
            )]);
        }
    }

    pub fn mark(&mut self, name: &'static str, which: usize, at: [f32; 2]) {
        self.marks.push((name, which, at));
    }
}

fn letters(d: Div, Type(large, high, heavy): Type, color: Hsla) -> Div {
    let d = d.text_size(px(large)).line_height(px(high));
    d.font_weight(FontWeight(heavy)).text_color(color)
}

/// A drawing of 24 by 24 in lines, from the page the design was made on.
fn lines(name: &str) -> &'static str {
    match name {
        "home" => "M4 11l8-7 8 7v8a1 1 0 0 1-1 1h-5v-6h-4v6H5a1 1 0 0 1-1-1z",
        "down" => "M7 10l5 5 5-5",
        "gear" => {
            "M4 8h10M18 8h2M4 16h2M10 16h10M14 8a2 2 0 1 0 4 0 2 2 0 0 0-4 0M6 16a2 2 0 1 0 4 0 2 2 0 0 0-4 0"
        }
        "hash" => "M9 4L7 20M17 4l-2 16M4 9h16M4 15h16",
        "bell" => "M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15zM10 20.5h4",
        "pin" => "M12 15v6M8 4h8l-1 6 3 4H6l3-4z",
        "search" => "M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM16 16l4.5 4.5",
        "plus" => "M12 5v14M5 12h14",
        "up" => "M12 19V5M6 11l6-6 6 6",
        "voice" => "M4 10v4h3l5 4V6L7 10zM15.5 9.5a4 4 0 0 1 0 5M18 7a8 8 0 0 1 0 10",
        "check" => "M5 12.5l4.5 4.5L19 7.5",
        "back" => "M14 6l-6 6 6 6",
        "lock" => "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",
        "people" => {
            "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM3 20c0-3.5 2.5-6 6-6s6 2.5 6 6M16 4.5a3.5 3.5 0 0 1 0 6M18 14.5c2 .8 3 2.8 3 5.5"
        }
        "spark" => "M12 4v16M4 12h16M7 7l10 10M17 7L7 17",
        "play" => "M8 5l11 7-11 7z",
        "auto" => "M12 4l2 6 6 2-6 2-2 6-2-6-6-2 6-2z",
        "key" => "M14 10a4 4 0 1 0-3.5 4L13 16.5V19h3v-3l-2.6-2.6A4 4 0 0 0 14 10z",
        "pen" => "M5 19l1-4L16 5l3 3L9 18zM14 7l3 3",
        "server" => "M5 4h14v7H5zM5 13h14v7H5zM8 7.5v.1M8 16.5v.1",
        "mini" => {
            "M4 9h16a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1zM17 13v.1"
        }
        "tower" => "M7 3h10v18H7zM10 7h4M12 16v.1",
        "phone" => "M8 3h8a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H8a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM11 18h2",
        "bang" => "M12 5v8M12 18v.1",
        "screen" => "M4 5h16v11H4zM9 20h6",
        "doc" => "M6 3.5h8l4 4v13H6zM14 3.5v4h4M9 12h6M9 16h6",
        "split" => "M12 21v-6M12 15c0-4-6-4-6-9M12 15c0-4 6-4 6-9",
        "stack" => "M12 4l8 4-8 4-8-4zM4 12l8 4 8-4M4 16l8 4 8-4",
        "pic" => "M4 5h16v14H4zM4 16l5-5 4 4 2-2 5 5M15 9v.1",
        _ => "",
    }
}
