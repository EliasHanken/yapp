//! The screen as YAPP calls it: what Pong looks like, in the shapes a game has.

use std::cell::RefCell;

use crate::say::State;
use crate::screen::{Rect, Screen as Pong};
use crate::size::{HIGH, WIDE};

wit_bindgen::generate!({ path: "../../crates/box-game/wit", world: "screen" });

/// The layers, from the lowest.
const FIELD: u8 = 0;
const WORDS: u8 = 1;
const MOVING: u8 = 2;

#[derive(Default)]
struct Drawn {
    pong: Pong,
    now: Millis,
    /// What the words were made of, and the moving things: only a change is drawn again.
    words: Option<([u8; 2], Option<&'static str>)>,
    moving: Vec<Rect>,
}

thread_local! {
    static DRAWN: RefCell<Drawn> = RefCell::default();
}

struct Half;

impl Guest for Half {
    fn start(_: u64) {
        std::panic::set_hook(Box::new(|why| log(&why.to_string())));
    }

    fn frame(now: Millis, what: Vec<Event>) -> Picture {
        DRAWN.with_borrow_mut(|drawn| drawn.frame(now, what))
    }
}

impl Drawn {
    fn frame(&mut self, now: Millis, what: Vec<Event>) -> Picture {
        let mut changes = Vec::new();
        self.pong.pass(now.saturating_sub(self.now) as f32 / 1000.0);
        self.now = now;
        for event in what {
            match event {
                Event::Table(table) => {
                    let me = table.players.into_iter().find(|p| p.seat == table.you);
                    self.pong.named(me.map(|me| me.name).unwrap_or_default());
                    self.words = None;
                    changes.push(layer(FIELD, field()));
                }
                Event::Control(control) => self.pong.control(control.number, control.down),
                Event::Shown(shown) => {
                    if let Some(state) = State::read(&shown.what) {
                        self.pong.shown(state, shown.heard);
                    }
                }
                Event::Told(_) => {}
            }
        }
        let words = Some((self.pong.points(), self.pong.line()));
        if self.words != words {
            self.words = words;
            changes.push(layer(WORDS, self.words()));
        }
        let moving = self.pong.moving();
        if self.moving != moving {
            changes.push(layer(MOVING, moving.iter().map(ink).collect()));
            self.moving = moving;
        }
        Picture {
            changes,
            say: self.pong.wishes().into_iter().map(|w| w.write()).collect(),
            aloud: self.pong.aloud(),
        }
    }

    fn words(&self) -> Vec<Item> {
        let half = WIDE / 2.0;
        let [mine, theirs] = self.pong.points();
        let mut items = vec![
            text(0.0, 14.0, half, 16.0, Theme::Quiet, self.pong.name()),
            text(half, 14.0, half, 16.0, Theme::Quiet, "Computer"),
            text(0.0, 36.0, half, 56.0, Theme::Ink, &mine.to_string()),
            text(half, 36.0, half, 56.0, Theme::Ink, &theirs.to_string()),
        ];
        if let Some(line) = self.pong.line() {
            items.push(text(0.0, 230.0, WIDE, 20.0, Theme::Ink, line));
        }
        items
    }
}

fn layer(layer: u8, items: Vec<Item>) -> Change {
    Change {
        layer,
        add: false,
        items,
    }
}

fn block(at: &Rect, radius: f32, fill: Theme) -> Item {
    Item::Block(Block {
        at: Area {
            x: at.x,
            y: at.y,
            w: at.w,
            h: at.h,
        },
        radius,
        fill: Colour::Theme(fill),
    })
}

fn ink(at: &Rect) -> Item {
    block(at, at.w / 2.0, Theme::Ink)
}

fn field() -> Vec<Item> {
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        w: WIDE,
        h: HIGH,
    };
    let dashes = (0..12).map(|n| Rect {
        x: WIDE / 2.0 - 1.0,
        y: n as f32 * 30.0 + 7.0,
        w: 2.0,
        h: 16.0,
    });
    let paper = block(&whole, 0.0, Theme::Paper);
    let line = dashes.map(|at| block(&at, 0.0, Theme::Edge));
    std::iter::once(paper).chain(line).collect()
}

fn text(x: f32, y: f32, w: f32, size: f32, colour: Theme, words: &str) -> Item {
    Item::Text(Text {
        at: Area {
            x,
            y,
            w,
            h: size * 1.3,
        },
        size,
        bold: size > 40.0,
        align: Align::Middle,
        colour: Colour::Theme(colour),
        words: words.to_owned(),
    })
}

export!(Half);
