//! What is made: a small picture that fills up as the parts get ready, which becomes a card,
//! which grows into its page and goes back. One thing all the way, in one place at a time.

use super::act::Act;
use super::job::Part;
use super::look::{BOLD, LABEL_BOLD, Out, R, SMALL, Type, blend, mix, part, r};
use super::motion::{Pace, Sp, all, lively, plain};

const LIFTS: [(&str, &str); 3] = [
    ("Squat", "5 sets of 5, 80 kg"),
    ("Bench press", "5 sets of 5, 55 kg"),
    ("Deadlift", "1 set of 5, 100 kg"),
];
/// Tonnes lifted in the weeks before this one, and what each lift adds to this one.
const WEEKS: [f32; 7] = [38.0, 52.0, 47.0, 64.0, 71.0, 83.0, 78.0];
const ADDS: [f32; 3] = [38.0, 28.0, 16.0];

/// The phone is drawn 300 wide and made as large as it's needed.
const PHONE: [f32; 2] = [300.0, 560.0];

pub struct Made {
    pub name: &'static str,
    parts: [Sp; 4],
    /// From the small picture to the card.
    card: Sp,
    /// From the card to the page.
    pub open: Sp,
    pub opened: bool,
    seen: Sp,
    lifts: [Sp; 3],
    /// Where the picture and the card are, set by whoever shows them.
    pub picture: R,
    pub place: R,
    pub foot: String,
}

impl Made {
    pub fn new() -> Made {
        let mut made = Made {
            name: "",
            parts: std::array::from_fn(|_| Sp::part(0.0)),
            card: Sp::part(0.0),
            open: Sp::part(0.0),
            opened: false,
            seen: Sp::fade(0.0),
            lifts: [1.0, 1.0, 0.0].map(Sp::part),
            picture: R::default(),
            place: R::default(),
            foot: String::new(),
        };
        made.seen.go(1.0, plain(0.3));
        made
    }

    pub fn show(&mut self, part: Part) {
        self.parts[part as usize].go(1.0, lively(0.5));
    }

    pub fn finish(&mut self, name: &'static str) {
        self.name = name;
        self.card.go(1.0, lively(0.46).after(0.12));
    }

    pub fn finished(&self) -> bool {
        self.card.to > 0.5
    }

    /// How far the picture has become the card.
    pub fn card_part(&self) -> f32 {
        part(self.card.v)
    }

    pub fn turn(&mut self, open: bool) {
        self.opened = open;
        self.open.go(
            open as u8 as f32,
            if open { lively(0.48) } else { plain(0.4) },
        );
    }

    pub fn lift(&mut self, i: usize) {
        let to = 1.0 - self.lifts[i].to;
        self.lifts[i].go(to, lively(0.3));
    }

    pub fn tick(&mut self, time: f32, pace: Pace) -> bool {
        let single = [&mut self.card, &mut self.open, &mut self.seen];
        let parts = self.parts.iter_mut().chain(&mut self.lifts);
        all(single.into_iter().chain(parts), time, pace)
    }

    /// Where a part of the phone is right now, for what flies there.
    pub fn goal(&self, part: Part) -> [f32; 2] {
        let down = [0.16, 0.42, 0.8, 0.9][part as usize];
        [
            self.picture.x + self.picture.w / 2.0,
            self.picture.y + self.picture.h * down,
        ]
    }

    /// Its frame in the text, when it has gone to be a page.
    pub fn left_behind(&self, out: &mut Out) {
        let seen = part(self.open.v * 2.0 - 1.0);
        if seen > 0.01 {
            let ink = out.ink;
            out.edge(self.place, 20.0, 1.0, ink.line.opacity(seen));
            out.text_in(self.place, "Open on the side", SMALL, ink.dim.opacity(seen));
        }
    }

    pub fn draw(&self, out: &mut Out, page: R) {
        let ink = out.ink;
        let (c, o) = (self.card.v, self.open.v);
        let seen = part(self.seen.v);
        let at = self.picture.to(self.place, c).to(page, o);
        let (c1, o1) = (part(c), part(o));
        if at.w < 8.0 {
            return;
        }
        let fill = blend(ink.raise, ink.sheet, o1).opacity(seen);
        let round = mix(18.0, 20.0, c1);
        match o1 > 0.01 {
            true => out.floating(at, round, fill, o1),
            false => out.box_(at, round, fill),
        }
        out.edge(at, round, 1.0, ink.line.opacity(seen));
        out.mark("card", 0, [at.x, at.y]);
        let (bar, foot) = (60.0 * o1, 56.0 * c1 * (1.0 - o1));
        let small = mix(at.w - 38.0, at.w * 0.5 + 24.0, c1);
        let large = (page.w - 60.0)
            .min((page.h - 116.0) / PHONE[1] * PHONE[0])
            .min(340.0);
        let wide = mix(small, large, o);
        let top = mix(mix(12.0, 18.0, c1), 84.0, o);
        let inner = r(at.x, at.y + bar, at.w, at.h - bar - foot);
        out.clip(inner, |out| {
            let phone = r(
                at.x + (at.w - wide) / 2.0,
                at.y + top,
                wide,
                wide / PHONE[0] * PHONE[1],
            );
            self.phone(out, phone, seen);
        });
        if foot > 1.0 {
            self.foot(out, r(at.x, at.foot() - foot, at.w, foot), c1 * (1.0 - o1));
        }
        if bar > 1.0 {
            self.bar(out, r(at.x, at.y, at.w, bar), part(o1 * 2.0 - 1.0));
        }
    }

    fn foot(&self, out: &mut Out, at: R, seen: f32) {
        let ink = out.ink;
        out.box_(
            r(at.x + 1.0, at.y, at.w - 2.0, 1.0),
            0.0,
            ink.line.opacity(seen),
        );
        let (x, y) = (at.x + 16.0, at.y + 7.0);
        out.text(x, y, self.name, BOLD, ink.text.opacity(seen));
        out.text(x, y + 21.0, &self.foot, SMALL, ink.dim.opacity(seen));
        let more = r(x + self.foot.len() as f32 * 6.6, y + 24.0, 14.0, 14.0);
        out.icon_of("down", more, 2.0, ink.dim.opacity(seen));
        out.button(
            Act::Steps,
            r(at.x + 6.0, at.y + 5.0, 200.0, at.h - 10.0),
            12.0,
            ink.act.opacity(0.0),
        );
        let button = r(at.end() - 92.0, at.y + 11.0, 80.0, 34.0);
        out.button(Act::OpenCard, button, 99.0, ink.act.opacity(seen));
        out.text_in(button, "Open it", LABEL_BOLD, ink.on.opacity(seen));
    }

    fn bar(&self, out: &mut Out, at: R, seen: f32) {
        let ink = out.ink;
        let back = r(at.x + 12.0, at.y + 12.0, 36.0, 36.0);
        out.button(Act::Back, back, 99.0, ink.raise.opacity(seen));
        out.icon_of("back", back.less(8.0), 2.0, ink.text.opacity(seen));
        out.text(
            at.x + 60.0,
            at.y + 19.0,
            self.name,
            BOLD,
            ink.text.opacity(seen),
        );
        let phone = r(at.end() - 186.0, at.y + 12.0, 174.0, 36.0);
        out.button(Act::Phone, phone, 99.0, ink.raise.opacity(seen));
        out.text_in(
            phone,
            "Put it on my iPhone",
            LABEL_BOLD,
            ink.text.opacity(seen),
        );
    }

    fn phone(&self, out: &mut Out, at: R, seen: f32) {
        let ink = out.ink;
        let u = at.w / PHONE[0];
        let place = |x: f32, y: f32, w: f32, h: f32| r(at.x + x * u, at.y + y * u, w * u, h * u);
        // Whole half points, or every letter is made anew in every size on the way.
        let kind =
            |size: f32, heavy: f32| Type((size * u * 2.0).round() / 2.0, size * 1.35 * u, heavy);
        out.box_(at, 44.0 * u, ink.raise2.opacity(seen));
        out.box_(at.less(7.0 * u), 37.0 * u, ink.sheet.opacity(seen));
        // Empty places for what isn't there yet.
        let empty = |p: f32| ink.raise.opacity(seen * (1.0 - part(p)));
        let [title, lifts, weeks, server] = [0, 1, 2, 3].map(|i| self.parts[i].v);
        out.box_(place(28.0, 50.0, 110.0, 26.0), 9.0 * u, empty(title));
        let rise = |p: f32| 14.0 * (1.0 - p);
        let text = ink.text.opacity(seen * part(title));
        let y = at.y + (40.0 + rise(title)) * u;
        out.text(at.x + 28.0 * u, y, "Today", kind(32.0, 700.0), text);
        let soft = ink.soft.opacity(seen * part(title));
        let about = "Leg day, about 40 minutes";
        out.text(
            at.x + 28.0 * u,
            y + 44.0 * u,
            about,
            kind(15.5, 400.0),
            soft,
        );
        for (i, ((name, sets), done)) in LIFTS.iter().zip(&self.lifts).enumerate() {
            let line = place(20.0, 118.0 + 65.0 * i as f32, 260.0, 58.0);
            out.box_(line, 18.0 * u, ink.raise.opacity(seen));
            let here = part(lifts * 1.6 - 0.3 * i as f32);
            let low = 12.0 * (1.0 - here) * u;
            let (x, y) = (line.x + 16.0 * u, line.y + low);
            let (bright, soft) = (ink.text.opacity(seen * here), ink.soft.opacity(seen * here));
            out.text(x, y + 8.0 * u, name, kind(16.0, 620.0), bright);
            out.text(x, y + 30.0 * u, sets, kind(13.0, 400.0), soft);
            let knob = r(line.end() - 42.0 * u, y + 16.0 * u, 26.0 * u, 26.0 * u);
            out.edge(knob, 99.0, 2.0 * u, ink.dim.opacity(seen * here));
            let t = done.v.max(0.0) * here;
            out.box_(
                knob.less(13.0 * u * (1.0 - t)),
                99.0,
                ink.live.opacity(part(t * 3.0)),
            );
            let check = ink.sheet.opacity(part(t * 2.0 - 1.0));
            out.icon_of("check", knob.less(5.0 * u), 2.8, check);
            if self.opened && here > 0.9 {
                out.spot(Act::Lift(i), line);
            }
        }
        let here = seen * part(weeks);
        let y = at.y + 322.0 * u;
        let bold = kind(16.0, 620.0);
        out.text(
            at.x + 28.0 * u,
            y,
            "Last 8 weeks",
            bold,
            ink.text.opacity(here),
        );
        let tonnes = "in tonnes";
        out.text_to(
            at.end() - 28.0 * u,
            y,
            tonnes,
            kind(13.0, 400.0),
            ink.soft.opacity(here),
        );
        let now: f32 = 14.0
            + ADDS
                .iter()
                .zip(&self.lifts)
                .map(|(a, l)| a * l.v)
                .sum::<f32>();
        for (i, week) in WEEKS.into_iter().chain([now]).enumerate() {
            let t = (weeks * 1.8 - 0.11 * i as f32).clamp(0.0, 1.06);
            let high = mix(6.0, week * 1.1, t);
            let bar = place(28.0 + 31.5 * i as f32, 466.0 - high, 23.0, high);
            let color = if i == 7 { ink.live } else { ink.raise2 };
            out.box_(bar, 7.0 * u, blend(ink.raise, color, part(t)).opacity(seen));
        }
        let here = seen * part(server);
        let dot = place(30.0, 496.0 + rise(server), 8.0, 8.0);
        out.box_(dot, 99.0, ink.live.opacity(here));
        let kept = "Kept on our Linux server";
        let y = at.y + (491.0 + rise(server)) * u;
        out.text(
            at.x + 46.0 * u,
            y,
            kept,
            kind(13.0, 400.0),
            ink.soft.opacity(here),
        );
    }
}
