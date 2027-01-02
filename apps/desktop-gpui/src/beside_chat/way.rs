//! The way between a card in the chat and the place it opens in.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui::{Bounds, Pixels, point, px};

use super::cards::{Card, Cards, Lies};
use crate::motion::{GOES_BACK, Moving, OPENS, between};

/// What has no card in sight comes so far from the side, and goes there.
const FROM_THE_SIDE: f32 = 28.0;

#[derive(Clone)]
pub(crate) struct Way {
    pub(super) card: Card,
    /// 0 at the card, 1 in its place.
    there: Moving,
    /// Where the card was last, while it's known.
    from: Rc<RefCell<Option<Lies>>>,
    /// How far it was as the page first said where its picture goes.
    told: Rc<Cell<Option<f32>>>,
}

impl Way {
    pub(super) fn new(card: Card, now: Instant) -> Self {
        Way {
            card,
            there: Moving::share(0.0, now),
            from: Rc::default(),
            told: Rc::default(),
        }
    }

    pub(super) fn opens(&mut self, now: Instant) {
        self.there.go(1.0, OPENS, now);
    }

    pub(super) fn goes_back(&mut self, cards: &Cards, now: Instant) {
        // It doesn't fly to where the card was before you scrolled.
        *self.from.borrow_mut() = cards.find(&self.card);
        self.there.go(0.0, GOES_BACK, now);
    }

    pub(super) fn stand(&mut self, at: f32, now: Instant) {
        self.there.stand(at, now);
    }

    pub(super) fn moves(&self, now: Instant) -> bool {
        self.there.moves(now)
    }

    pub(super) fn at(&self, now: Instant) -> f32 {
        self.there.at(now)
    }

    /// The page says where its picture goes: how much of that counts yet. One that's told midway
    /// doesn't jump.
    pub(super) fn knows_goal(&self, there: f32) -> f32 {
        let told = self.told.get().unwrap_or(there);
        self.told.set(Some(told));
        match told > 0.99 {
            true => 1.0,
            false => ((there - told) / (1.0 - told)).clamp(0.0, 1.0),
        }
    }

    /// Where the card is now, or was when it was seen last.
    pub(super) fn card_is(&self, cards: &Cards) -> Option<Lies> {
        let mut from = self.from.borrow_mut();
        if let Some(now) = cards.find(&self.card) {
            *from = Some(now);
        }
        from.clone()
    }
}

/// The box `there` of the way from `card` to `place`; one without a card only moves over.
pub(super) fn on_the_way(
    card: Option<Bounds<Pixels>>,
    place: Bounds<Pixels>,
    there: f32,
) -> Bounds<Pixels> {
    let Some(card) = card else {
        let aside = px(FROM_THE_SIDE * (1.0 - there));
        return place + point(aside, px(0.0));
    };
    from_to(card, place, there)
}

/// Each edge `there` of the way.
pub(super) fn from_to(from: Bounds<Pixels>, to: Bounds<Pixels>, there: f32) -> Bounds<Pixels> {
    let edge = |a: Pixels, b: Pixels| px(between(a.into(), b.into(), there));
    let (left, top) = (edge(from.left(), to.left()), edge(from.top(), to.top()));
    let right = edge(from.right(), to.right()).max(left);
    let foot = edge(from.bottom(), to.bottom()).max(top);
    Bounds::from_corners(point(left, top), point(right, foot))
}
