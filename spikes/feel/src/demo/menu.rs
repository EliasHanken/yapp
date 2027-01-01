//! A menu that grows from what was pressed, and goes back into it.

use super::act::{Act, Choice, Pick};
use super::look::{BOLD, Out, R, SMALL, Type, mix, part, r};
use super::motion::{Pace, Sp, all, lively, plain};

pub struct Item {
    pub choice: Choice,
    pub name: &'static str,
    pub about: &'static str,
    pub icon: &'static str,
    pub chosen: bool,
    /// A few words at its right, like "Asleep".
    pub side: &'static str,
}

pub struct Menu {
    pub pick: Pick,
    pub open: bool,
    pub items: Vec<Item>,
    grow: Sp,
    lines: Vec<Sp>,
}

const WIDE: f32 = 348.0;
const HIGH: f32 = 50.0;

impl Menu {
    pub fn new(pick: Pick, items: Vec<Item>) -> Menu {
        let lines = items.iter().map(|_| Sp::part(0.0)).collect();
        let mut menu = Menu {
            pick,
            open: false,
            items,
            grow: Sp::part(0.0),
            lines,
        };
        menu.turn(true);
        menu
    }

    pub fn turn(&mut self, open: bool) {
        if self.open == open {
            return;
        }
        self.open = open;
        let count = self.lines.len();
        match open {
            true => self.grow.go(1.0, lively(0.28)),
            false => self.grow.go(0.0, plain(0.17)),
        }
        for (i, line) in self.lines.iter_mut().enumerate() {
            // The nearest to the button first.
            let wait = 0.03 + 0.018 * (count - 1 - i) as f32;
            match open {
                true => line.go(1.0, plain(0.26).after(wait)),
                false => line.go(0.0, plain(0.1)),
            }
        }
    }

    pub fn tick(&mut self, time: f32, pace: Pace) -> bool {
        all(self.lines.iter_mut().chain([&mut self.grow]), time, pace)
    }

    pub fn gone(&self) -> bool {
        !self.open && self.grow.v < 0.01
    }

    /// `from` is the button; the menu stands over it, its foot at `foot`.
    pub fn draw(&self, out: &mut Out, from: R, foot: f32, far: f32) {
        let ink = out.ink;
        let t = self.grow.v.max(0.0);
        let high = 12.0 + HIGH * self.items.len() as f32;
        let full = r(from.x, foot - high, WIDE, high);
        let at = from.to(full, t);
        let seen = part(t * 5.0);
        let fill = ink.raise2.opacity(seen);
        out.floating(at, mix(from.h / 2.0, 20.0, part(t)), fill, seen);
        out.mark("menu", self.pick as usize, [at.x, at.y]);
        out.clip(at, |out| {
            for (i, (item, here)) in self.items.iter().zip(&self.lines).enumerate() {
                let here = part(here.v);
                let y = at.foot() - high + 6.0 + HIGH * i as f32 + 10.0 * far * (1.0 - here);
                let line = r(at.x + 6.0, y, at.w - 12.0, HIGH);
                if self.open {
                    let back = match item.chosen {
                        true => ink.chosen.opacity(here),
                        false => ink.chosen.opacity(0.0),
                    };
                    out.button(Act::Item(i), line.less(1.0), 14.0, back);
                }
                let (bright, dim) = (ink.text.opacity(here), ink.soft.opacity(here));
                out.icon(item.icon, r(line.x + 12.0, y + 15.0, 20.0, 20.0), bright);
                let name = Type(14.5, 20.0, BOLD.2);
                out.text(line.x + 44.0, y + 6.0, item.name, name, bright);
                out.text(
                    line.x + 44.0,
                    y + 25.0,
                    item.about,
                    Type(12.5, 18.0, SMALL.2),
                    dim,
                );
                let right = line.end() - 12.0;
                match item.chosen {
                    true => {
                        out.icon_of("check", r(right - 18.0, y + 16.0, 18.0, 18.0), 2.2, bright)
                    }
                    false => out.text_to(right, y + 6.0, item.side, SMALL, dim),
                }
            }
        });
    }
}
