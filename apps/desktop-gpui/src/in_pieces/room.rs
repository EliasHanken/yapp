//! The room the pictures have at the end of the chat, which then is their message's. It stands on
//! its foot: what comes later comes above what's there, so the pictures stay where they are.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{AnyElement, IntoElement as _, ParentElement as _, Styled as _, canvas, div, px};

use crate::motion::{self, Moving};

/// What's in it may differ by this from one frame to the next without being higher.
const SAME: f32 = 0.5;
/// What's higher than this takes longer: as long as any way that far.
const HIGH: f32 = 200.0;

#[derive(Clone)]
pub(crate) struct Room {
    began: Instant,
    /// How high it is at first.
    from: f32,
    /// How high it is in points, once it's known how high it will be.
    high: Rc<Cell<Option<Moving>>>,
    closes: bool,
    /// It's as large as what's in it, and moves no more.
    stands: bool,
}

impl Room {
    /// Opens from as many points as the chat got higher by, so that the chat doesn't go down first.
    pub(super) fn opens(from: f32, now: Instant) -> Self {
        Room {
            began: now,
            from,
            high: Rc::default(),
            closes: false,
            stands: false,
        }
    }

    /// Nothing comes in it after all.
    pub(super) fn closes(&mut self, now: Instant) {
        self.closes = true;
        let high = self.high.get();
        let mut high = high.unwrap_or_else(|| Moving::points(self.from, now));
        high.go(0.0, motion::LEAVING, now);
        self.high.set(Some(high));
    }

    /// Less motion was asked for, or nobody sees it: it's where it goes at once.
    pub(super) fn stands(&mut self) {
        self.stands = true;
    }

    pub(super) fn moves(&self, now: Instant) -> bool {
        !self.stands && self.high.get().is_none_or(|high| high.moves(now))
    }

    /// What's in it turned out to be this high.
    fn measured(&self, points: f32, now: Instant) {
        if self.closes {
            return;
        }
        let (mut high, from) = match self.high.get() {
            Some(high) if (high.goal() - points).abs() < SAME => return,
            Some(high) => (high, now),
            None => (Moving::points(self.from, self.began), self.began),
        };
        let by = match points > HIGH {
            true => motion::trip(points),
            false => motion::ROOM,
        };
        high.go(points, by, from);
        self.high.set(Some(high));
    }

    /// `inside`, as far as there's room for it `now`.
    pub(crate) fn around(&self, inside: AnyElement, now: Instant) -> AnyElement {
        if self.stands {
            return inside;
        }
        let room = self.clone();
        let measures = canvas(
            move |bounds, window, _| {
                room.measured(bounds.size.height.into(), now);
                window.request_animation_frame();
            },
            |_, _, _, _| {},
        );
        let high = self.high.get().map_or(self.from, |high| high.at(now));
        div()
            .relative()
            .w_full()
            .h(px(high))
            .overflow_hidden()
            .child(
                (div().absolute().bottom_0().left_0().w_full())
                    .child(inside)
                    .child(measures.absolute().top_0().left_0().size_full()),
            )
            .into_any_element()
    }
}
