//! The app round it, drawn simply: places, channels, people, agents and computers.

use gpui::Window;

use super::look::{BODY, BOLD, HEAD, LABEL, LABEL_BOLD, Out, R, SMALL, Type, r, tall, wide};
use super::world::{AGENTS, By, COMPUTERS, Said};
use crate::dots::{Ball, State};

/// Where the parts of the app are.
#[derive(Clone, Copy)]
pub struct Plan {
    pub rail: R,
    pub side: R,
    pub chat: R,
    pub info: R,
    /// The page when it's fully open.
    pub page: R,
}

/// Small letters over a list.
const OVER: Type = Type(12.5, 18.0, 600.0);

impl Plan {
    /// `open` is how far the page is there.
    pub fn new(app: R, open: f32) -> Plan {
        let page = (app.w * 0.41).min(560.0);
        let rail = r(app.x, app.y, 68.0, app.h);
        let slim = if app.w < 1240.0 { 204.0 } else { 248.0 };
        let side = r(rail.end(), app.y, slim, app.h);
        let calm = if app.w < 1240.0 { 226.0 } else { 270.0 };
        let info = calm + (page + 16.0 - calm) * open;
        let chat = r(
            side.end(),
            app.y + 8.0,
            app.end() - info - side.end(),
            app.h - 16.0,
        );
        Plan {
            rail,
            side,
            chat,
            info: r(app.end() - calm, app.y, calm, app.h),
            page: r(app.end() - page - 8.0, app.y + 8.0, page, app.h - 16.0),
        }
    }
}

/// Somebody's round picture, or an agent's empty place for its ball.
fn face(out: &mut Out, at: R, by: By, seen: f32) {
    let ink = out.ink;
    match by {
        By::Person(two, _) => {
            out.box_(at, 99.0, ink.raise2.opacity(seen));
            let kind = Type(at.w * 0.34, at.w * 0.5, 600.0);
            out.text_in(at, two, kind, ink.soft.opacity(seen));
        }
        By::Agent(_) => out.edge(at, 99.0, 1.0, ink.line.opacity(seen)),
    }
}

fn row(out: &mut Out, at: R, icon: &'static str, name: &str, now: bool) {
    let ink = out.ink;
    if now {
        out.box_(at, 13.0, ink.chosen);
    }
    let y = at.y + at.h / 2.0;
    let color = if now { ink.text } else { ink.soft };
    out.icon(icon, r(at.x + 12.0, y - 9.0, 18.0, 18.0), color);
    out.text(at.x + 40.0, y - 11.0, name, BODY, color);
}

pub fn left(out: &mut Out, plan: &Plan) {
    let ink = out.ink;
    let (x, mut y) = (plan.rail.x + 12.0, plan.rail.y + 14.0);
    for (i, name) in ["", "NL", "TT", ""].into_iter().enumerate() {
        let at = r(x, y, 44.0, 44.0);
        let (fill, color) = match i {
            1 => (ink.act, ink.on),
            _ => (ink.raise, ink.soft),
        };
        out.box_(at, 15.0, fill);
        match i {
            0 => out.icon("home", at.less(11.0), color),
            3 => out.icon("plus", at.less(11.0), color),
            _ => out.text_in(at, name, LABEL_BOLD, color),
        }
        if i == 2 {
            out.box_(r(at.end() - 9.0, at.y - 3.0, 12.0, 12.0), 99.0, ink.sheet);
            out.box_(r(at.end() - 7.0, at.y - 1.0, 8.0, 8.0), 99.0, ink.new);
        }
        y += 54.0;
    }
    let s = plan.side;
    let (x, w) = (s.x + 6.0, s.w - 14.0);
    out.text(x + 12.0, s.y + 24.0, "Northlight", BOLD, ink.text);
    out.icon_of("down", r(x + 92.0, s.y + 28.0, 14.0, 14.0), 2.0, ink.dim);
    let mut y = s.y + 74.0;
    out.text(x + 12.0, y, "Channels", OVER, ink.dim);
    y += 24.0;
    for (i, name) in ["general", "releases", "design", "ideas"]
        .into_iter()
        .enumerate()
    {
        row(out, r(x, y, w, 40.0), "hash", name, i == 0);
        if i == 2 {
            let badge = r(x + w - 34.0, y + 10.0, 22.0, 20.0);
            out.box_(badge, 99.0, ink.raise2);
            out.text_in(badge, "3", Type(12.5, 18.0, 600.0), ink.text);
        }
        y += 42.0;
    }
    y += 16.0;
    out.text(x + 12.0, y, "Voice", OVER, ink.dim);
    y += 24.0;
    row(out, r(x, y, w, 40.0), "voice", "Studio", false);
    out.box_(r(x + w - 22.0, y + 16.0, 8.0, 8.0), 99.0, ink.live);
    for (two, name) in [("MI", "Mika"), ("RO", "Robin")] {
        y += 38.0;
        face(
            out,
            r(x + 38.0, y + 5.0, 26.0, 26.0),
            By::Person(two, name),
            1.0,
        );
        out.text(x + 74.0, y + 7.0, name, BODY, ink.soft);
    }
    let bar = r(x, s.foot() - 66.0, w, 56.0);
    out.box_(bar, 18.0, ink.raise);
    face(
        out,
        r(bar.x + 10.0, bar.y + 10.0, 36.0, 36.0),
        super::world::YOU,
        1.0,
    );
    out.box_(r(bar.x + 35.0, bar.y + 35.0, 12.0, 12.0), 99.0, ink.raise);
    out.box_(r(bar.x + 37.0, bar.y + 37.0, 8.0, 8.0), 99.0, ink.live);
    out.text(bar.x + 58.0, bar.y + 8.0, "Kim", BOLD, ink.text);
    out.text(
        bar.x + 58.0,
        bar.y + 28.0,
        "Shipping things",
        SMALL,
        ink.dim,
    );
    out.icon(
        "gear",
        r(bar.end() - 30.0, bar.y + 18.0, 20.0, 20.0),
        ink.soft,
    );
}

/// The channel's head and who is in the call.
pub fn top(out: &mut Out, chat: R) {
    let ink = out.ink;
    out.box_(r(chat.x, chat.y, chat.w, 60.0), 20.0, ink.sheet);
    out.icon("hash", r(chat.x + 20.0, chat.y + 20.0, 20.0, 20.0), ink.dim);
    out.text(
        chat.x + 48.0,
        chat.y + 18.0,
        "general",
        Type(17.0, 24.0, HEAD.2),
        ink.text,
    );
    if chat.w > 560.0 {
        let about = "What we're building this week";
        out.text(chat.x + 128.0, chat.y + 20.0, about, LABEL, ink.dim);
    }
    for (i, icon) in ["bell", "pin", "search"].into_iter().enumerate() {
        let x = chat.end() - 126.0 + 38.0 * i as f32;
        out.icon(icon, r(x, chat.y + 20.0, 20.0, 20.0), ink.soft);
    }
    let call = r(chat.x + 12.0, chat.y + 60.0, chat.w - 24.0, 52.0);
    out.box_(call, 20.0, ink.raise);
    out.icon(
        "voice",
        r(call.x + 16.0, call.y + 16.0, 20.0, 20.0),
        ink.live,
    );
    out.text(call.x + 46.0, call.y + 15.0, "Studio", BOLD, ink.text);
    let who = "Mika and Robin are in";
    out.text(call.x + 102.0, call.y + 15.0, who, BODY, ink.soft);
    let join = r(call.end() - 74.0, call.y + 9.0, 64.0, 34.0);
    out.box_(join, 99.0, ink.raise2);
    out.text_in(join, "Join", LABEL_BOLD, ink.text);
}

/// What each agent is at, in two words.
fn status(state: State) -> &'static str {
    match state {
        State::YourYes | State::Waiting => "Waits",
        State::Done | State::Idle => "Ready",
        State::Stuck => "Trouble",
        State::Background => "In the background",
        State::Searching => "Searching",
        State::Reading => "Reading",
        State::Editing => "Writing",
        State::Reasoning => "Thinking",
        State::Using => "Trying it",
        _ => "Working",
    }
}

/// Who and what is here. `busy` says which computers something runs on.
pub fn right(out: &mut Out, info: R, (balls, life): (&[Ball], f64), busy: &[usize], seen: f32) {
    if seen < 0.01 {
        return;
    }
    let ink = out.ink;
    let (bright, soft, dim) = (
        ink.text.opacity(seen),
        ink.soft.opacity(seen),
        ink.dim.opacity(seen),
    );
    let (x, end) = (info.x + 20.0, info.end() - 20.0);
    out.text(x, info.y + 24.0, "About", BOLD, bright);
    // Closer together where the window is low.
    let row = ((info.h - 204.0) / 13.0).clamp(28.0, 38.0);
    let mut y = info.y + 70.0;
    out.text(x, y, "Agents", OVER, dim);
    y += 26.0;
    for (who, ball) in AGENTS.iter().zip(balls) {
        out.ball(ball, [x + 13.0, y + 17.0], 26.0, life, seen);
        out.text(x + 38.0, y + 6.0, who.name(), BODY, bright);
        let words = status(ball.state);
        out.text_to(end, y + 7.0, words, SMALL, dim);
        y += row;
    }
    y += 18.0;
    out.text(x, y, "People, 3 online", OVER, dim);
    y += 26.0;
    for (two, name, at) in [
        ("KI", "Kim", "Shipping"),
        ("MI", "Mika", "In Studio"),
        ("RO", "Robin", "In Studio"),
        ("NO", "Noor", "Away"),
    ] {
        face(out, r(x, y + 4.0, 26.0, 26.0), By::Person(two, name), seen);
        out.text(
            x + 38.0,
            y + 6.0,
            name,
            BODY,
            if at == "Away" { soft } else { bright },
        );
        out.text_to(end, y + 7.0, at, SMALL, dim);
        y += row;
    }
    y += 18.0;
    out.text(x, y, "Computers", OVER, dim);
    y += 26.0;
    for (i, c) in COMPUTERS.iter().enumerate() {
        let (words, dot) = match (busy.contains(&i), c.awake) {
            (true, _) => ("Busy", ink.live),
            (_, true) => ("Awake", ink.live),
            _ => ("Asleep", ink.dim),
        };
        out.icon(c.icon, r(x + 3.0, y + 7.0, 20.0, 20.0), soft);
        out.text(
            x + 38.0,
            y + 6.0,
            c.name,
            BODY,
            if c.awake { bright } else { soft },
        );
        out.text_to(end - 14.0, y + 7.0, words, SMALL, dim);
        out.box_(r(end - 7.0, y + 14.0, 7.0, 7.0), 99.0, dot.opacity(seen));
        y += row;
    }
}

/// How high a message is in lines of `width`.
pub fn high(words: &str, liked: bool, width: f32, window: &Window) -> f32 {
    42.0 + tall(words, BODY, width, 0, window).0 + if liked { 36.0 } else { 0.0 }
}

/// The name over a message, and a small label for what isn't a person.
pub fn by(out: &mut Out, at: R, by: By, (time, tag): (&str, &str), seen: f32, window: &Window) {
    let ink = out.ink;
    let name = match by {
        By::Person(_, name) => name,
        By::Agent(who) => who.name(),
    };
    face(out, r(at.x, at.y + 10.0, 40.0, 40.0), by, seen);
    let (mut x, y) = (at.x + 54.0, at.y + 8.0);
    out.text(x, y, name, BOLD, ink.text.opacity(seen));
    x += wide(name, BOLD, window) + 8.0;
    if !tag.is_empty() {
        let kind = Type(12.5, 18.0, 400.0);
        let chip = r(x, y + 1.0, wide(tag, kind, window) + 14.0, 20.0);
        out.box_(chip, 7.0, ink.raise2.opacity(seen));
        out.text_in(chip, tag, kind, ink.soft.opacity(seen));
        x = chip.end() + 8.0;
    }
    out.text(x, y + 1.0, time, SMALL, ink.dim.opacity(seen));
}

pub fn said(out: &mut Out, at: R, said: &Said, ball: &Ball, life: f64, window: &Window) {
    let ink = out.ink;
    let tag = match said.by {
        By::Agent(_) => "Agent",
        By::Person(..) => "",
    };
    by(out, at, said.by, (said.time, tag), 1.0, window);
    if let By::Agent(_) = said.by {
        out.ball(ball, [at.x + 20.0, at.y + 30.0], 40.0, life, 1.0);
    }
    let width = at.w - 54.0;
    out.lines(at.x + 54.0, at.y + 31.0, width, said.words, BODY, ink.text);
    let (high, _) = tall(said.words, BODY, width, 0, window);
    for (i, (face, many)) in said.liked.iter().enumerate() {
        let chip = r(
            at.x + 54.0 + 58.0 * i as f32,
            at.y + 37.0 + high,
            52.0,
            27.0,
        );
        out.box_(chip, 99.0, ink.raise);
        out.text(
            chip.x + 9.0,
            chip.y + 4.0,
            face,
            Type(13.0, 19.0, 400.0),
            ink.text,
        );
        out.text(
            chip.x + 32.0,
            chip.y + 4.0,
            many,
            Type(13.0, 19.0, 500.0),
            ink.soft,
        );
    }
}
