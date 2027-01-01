//! What is made: a small picture beside the steps, which becomes a card once it's done. One thing all
//! the way, in one place at a time. A newer picture of it fades in over the one before.

use gpui::{
    InteractiveElement as _, IntoElement as _, ObjectFit, ParentElement as _, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, img, px,
};

use super::sheet::{BOLD, LABEL_BOLD, Out, R, SMALL, letters, mix, part, r};
use super::springs::{Moment, Sp, all};
use super::steps::{pressed, pressed_line};
use super::{Made, OnPress, Picture, Press, Says};
use crate::icons::Icon;
use crate::motion::{lively, plain};

/// How wide the card is at most, and how high.
pub(super) const CARD: [f32; 2] = [400.0, 236.0];
const FOOT: f32 = 56.0;
/// How round the corners of a tall picture are, by its width: as those of a phone.
const ROUND: f32 = 44.0 / 300.0;

pub(super) struct Card {
    /// The picture that's shown, and the one before it while that one goes.
    now: Option<Picture>,
    before: Option<Picture>,
    fades: Sp,
    /// From the small picture to the card.
    card: Sp,
    seen: Sp,
    /// How high the card is: without a picture only its words.
    pub high: Sp,
    /// Where the picture and the card are, set by whoever shows them.
    pub picture: R,
    pub place: R,
}

impl Card {
    pub fn new(made: &Made, at: Moment) -> Card {
        let mut card = Card {
            now: None,
            before: None,
            fades: Sp::part(1.0, at),
            card: Sp::part(0.0, at),
            seen: Sp::part(0.0, at),
            high: Sp::px(high(made), at),
            picture: R::default(),
            place: R::default(),
        };
        card.shows(made, at);
        card
    }

    pub fn shows(&mut self, made: &Made, at: Moment) {
        self.high.go(high(made), plain(360.0), at);
        let id = |picture: &Option<Picture>| picture.as_ref().map(|picture| picture.id);
        if id(&self.now) != id(&made.picture) {
            self.before = std::mem::replace(&mut self.now, made.picture.clone());
            self.fades = Sp::part(0.0, at);
            self.fades.go(1.0, plain(300.0), at);
        }
        if self.now.is_some() {
            self.seen.go(1.0, plain(300.0), at);
        }
    }

    pub fn has_picture(&self) -> bool {
        self.now.is_some()
    }

    pub fn finish(&mut self, at: Moment) {
        self.card.go_later(1.0, lively(460.0), 120, at);
        self.seen.go(1.0, plain(300.0), at);
    }

    pub fn finished(&self) -> bool {
        self.card.to > 0.5
    }

    /// How far the picture has become the card.
    pub fn card_part(&self) -> f32 {
        part(self.card.v)
    }

    pub fn tick(&mut self, at: Moment) -> bool {
        let moves = all(
            [
                &mut self.fades,
                &mut self.card,
                &mut self.seen,
                &mut self.high,
            ],
            at,
        );
        if self.fades.v >= 1.0 {
            self.before = None;
        }
        moves
    }

    pub fn draw(&self, out: &mut Out, says: &Says, open: bool, on_press: &OnPress) {
        let Some(made) = &says.made else { return };
        let c = out.colors();
        let seen = part(self.seen.v);
        // Without a picture it's only there once it's done.
        let at = match self.has_picture() && self.picture.w > 1.0 {
            true => self.picture.to(self.place, self.card.v),
            false if self.finished() => self.place,
            false => return,
        };
        let there = self.card_part();
        if at.w < 8.0 {
            return;
        }
        let round = mix(18.0, 20.0, there);
        out.box_(at, round, c.panel.opacity(seen));
        out.mark("card", [at.x, at.y]);
        let foot = FOOT * there;
        let inside = r(at.x + 1.0, at.y + 1.0, at.w - 2.0, at.h - 2.0 - foot);
        for (picture, seen) in [
            (&self.before, seen * (1.0 - part(self.fades.v))),
            (&self.now, seen * part(self.fades.v)),
        ] {
            if let Some(picture) = picture {
                out.add(drawn(picture, inside, [round - 1.0, there], seen));
            }
        }
        if let Some(says) = &made.says
            && self.now.is_some()
        {
            let named = Out::named(inside, "work-picture").role(Role::Image);
            out.add(named.aria_label(gpui::SharedString::from(says.clone())));
        }
        out.edge(at, round, c.line.opacity(seen));
        if foot > 1.0 {
            let foot = r(at.x, at.foot() - foot, at.w, FOOT);
            let steps = (!says.steps.is_empty()).then_some(open);
            self.foot(out, made, &says.foot, foot, (there, steps), on_press);
        }
    }

    fn foot(
        &self,
        out: &mut Out,
        made: &Made,
        words: &str,
        at: R,
        (seen, steps): (f32, Option<bool>),
        on_press: &OnPress,
    ) {
        let c = out.colors();
        if self.has_picture() {
            let line = r(at.x + 1.0, at.y, at.w - 2.0, 1.0);
            out.box_(line, 0.0, c.line.opacity(seen));
        }
        let (x, y) = (at.x + 16.0, at.y + 7.0);
        let most = at.w - 16.0 - 104.0;
        out.text([x, y], most, &made.name, BOLD, c.text.opacity(seen));
        let words = match &made.more {
            Some(more) => format!("{words} · {more}"),
            None => words.to_owned(),
        };
        // The sign stands right after the words, however long they are.
        let line = Out::place(r(x, y + 21.0, most, 20.0)).flex().items_center();
        let line = letters(line, SMALL, c.muted.opacity(seen)).gap(px(6.0));
        let said = gpui::div().min_w_0().truncate().child(words.clone());
        let line = line.child(said);
        let fold = steps.map(|open| match open {
            true => Icon::Fold,
            false => Icon::Unfold,
        });
        let fold = fold.map(|sign| crate::icons::icon(sign, 14.0, c.muted.opacity(seen)));
        out.add(line.children(fold));
        if seen < 0.5 {
            return;
        }
        let line = r(at.x + 6.0, at.y + 5.0, most + 12.0, at.h - 10.0);
        let label = format!("{}. {words}", made.name);
        if let Some(open) = steps {
            let label = format!("{label}. Steps");
            let id = "work-card-steps";
            let line = pressed_line(line, id, label, Press::Steps, on_press, &out.t);
            out.add(line.aria_expanded(open));
        } else {
            let named = Out::named(line, "work-card-says").role(Role::Note);
            out.add(named.aria_label(gpui::SharedString::from(label)));
        }
        let button = r(at.end() - 92.0, at.y + 11.0, 80.0, 34.0);
        out.add(open_it(button, &made.name, seen, on_press, out));
    }
}

fn high(made: &Made) -> f32 {
    if made.picture.is_some() {
        CARD[1]
    } else {
        FOOT
    }
}

fn open_it(at: R, name: &str, seen: f32, on_press: &OnPress, out: &Out) -> Stateful<gpui::Div> {
    let c = out.colors();
    let button = pressed(
        at,
        "work-open",
        format!("Open {name}"),
        Press::Made,
        on_press,
        &out.t,
    );
    let button = button
        .bg(c.act.opacity(seen))
        .hover(|s| s.bg(c.act.opacity(0.88)));
    let button = button.rounded_full().flex().items_center().justify_center();
    let words = letters(gpui::div(), LABEL_BOLD, c.on_act.opacity(seen));
    button.child(words.child("Open it"))
}

/// The picture from its top down: a tall one, as of a phone, stands in from the edges, and a wide one
/// fills the place.
fn drawn(picture: &Picture, at: R, [round, there]: [f32; 2], seen: f32) -> gpui::AnyElement {
    let size = picture.image.size(0);
    let (w, h) = (
        i32::from(size.width).max(1) as f32,
        i32::from(size.height).max(1) as f32,
    );
    let (wide, top) = match h > w {
        true => (
            mix(at.w - 38.0, at.w * 0.5 + 24.0, there),
            mix(12.0, 18.0, there),
        ),
        false => (at.w.max(at.h * w / h), 0.0),
    };
    let wide = wide.max(1.0);
    let corner = px(if h > w { wide * ROUND } else { round });
    let whole = r((at.w - wide) / 2.0, top, wide, wide * h / w);
    let picture = img(picture.image.clone())
        .size_full()
        .object_fit(ObjectFit::Fill)
        .rounded_t(corner);
    let picture = Out::place(whole).child(picture.opacity(seen));
    let inside = Out::place(at).overflow_hidden();
    inside.child(picture).into_any_element()
}
