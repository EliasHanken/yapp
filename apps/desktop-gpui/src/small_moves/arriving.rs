//! A message that comes as you read along: the chat makes room for it, so those above slide up
//! rather than jump, and it shows in that room.
//!
//! - [`Room`]: a row's own room, which opens as high as the row turns out to be. What you write
//!   yourself lands in one too (`landing.rs`).
//! - [`Arrivals`]: what just came at the end of a list, until it's in its place.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, IntoElement as _, ParentElement as _, Pixels, Styled as _, canvas, div, px,
};

use crate::motion::{self, Movement, Moving};
use crate::small_moves::{MOST_SETTLING, time};

#[cfg(test)]
mod tests;

/// Of several that came at once, each comes this long after the one before.
const NEXT: Duration = Duration::from_millis(30);
/// The room is there first: a line that's still cut off by its edge hardly shows.
const SHOWS_AFTER: Duration = Duration::from_millis(80);
/// What wasn't drawn within this time is no news any more: nobody saw the list.
const SEEN_WITHIN: Duration = Duration::from_secs(2);
/// A row higher than this takes longer: as long as any way that far.
const HIGH: f32 = 200.0;
/// What's drawn of a row may differ by this from one frame to the next without being higher.
const SAME: f32 = 0.5;

/// A way from 0 to 1.
pub(crate) fn goes(by: Movement, at: Instant) -> Moving {
    let mut way = Moving::share(0.0, at);
    way.go(1.0, by, at);
    way
}

/// How a row lies in its room while that opens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lies {
    /// From its top on, and what's beyond the room is cut off.
    Cut,
    /// From its top on, all of it.
    AtTheTop,
    /// Where it ends up as the room opens upwards, all of it.
    AtTheFoot,
}

/// The room a row makes for itself.
#[derive(Clone)]
pub(crate) struct Room {
    began: Instant,
    shows: Moving,
    /// In points, once it's known how high the row is.
    grows: Rc<Cell<Option<Moving>>>,
}

impl Room {
    /// Opens from `began` on; what's in it begins to show at `shows`.
    pub(crate) fn opens(began: Instant, shows: Instant) -> Self {
        Room {
            began,
            shows: goes(motion::LET_GO, shows),
            grows: Rc::default(),
        }
    }

    pub(crate) fn moves(&self, now: Instant) -> bool {
        // A row that's never drawn has no height, but its time passes too.
        let grows = (self.grows.get()).unwrap_or_else(|| goes(motion::ROOM, self.began));
        self.shows.moves(now) || grows.moves(now)
    }

    fn high(&self, now: Instant) -> Pixels {
        px(self.grows.get().map_or(0.0, |grows| grows.at(now)))
    }

    /// How much higher it will be.
    fn lacks(&self, now: Instant) -> Pixels {
        px((self.grows.get()).map_or(0.0, |grows| grows.goal() - grows.at(now)))
    }

    /// The row turned out to be this high. It may change on the way, as when a picture comes.
    fn measured(&self, high: f32, now: Instant) {
        let (mut grows, from) = match self.grows.get() {
            Some(grows) if (grows.goal() - high).abs() < SAME => return,
            Some(grows) => (grows, now),
            None => (Moving::points(0.0, self.began), self.began),
        };
        let by = match high > HIGH {
            true => motion::trip(high),
            false => motion::ROOM,
        };
        grows.go(high, by, from);
        self.grows.set(Some(grows));
    }

    /// `row` in its room, as far as that is open `now`.
    pub(crate) fn around(&self, row: AnyElement, lies: Lies, now: Instant) -> AnyElement {
        let room = self.clone();
        let measures = canvas(
            move |bounds, window, _| {
                room.measured(bounds.size.height.into(), now);
                window.request_animation_frame();
            },
            |_, _, _, _| {},
        );
        let low = match lies {
            Lies::AtTheFoot => self.lacks(now),
            Lies::Cut | Lies::AtTheTop => px(0.0),
        };
        let inside = div().absolute().top(-low).left_0().w_full();
        let place = div()
            .relative()
            .w_full()
            .h(self.high(now))
            .opacity(self.shows.at(now).clamp(0.0, 1.0))
            .child((inside.child(row)).child(measures.absolute().top_0().left_0().size_full()));
        match lies {
            Lies::Cut => place.overflow_hidden().into_any_element(),
            Lies::AtTheTop | Lies::AtTheFoot => place.into_any_element(),
        }
    }
}

/// What just came at the end of a list.
#[derive(Default)]
pub(crate) struct Arrivals {
    rows: Vec<Arrival>,
    /// Held by whoever fetches what was missed: what comes meanwhile isn't news.
    catching_up: Rc<()>,
}

struct Arrival {
    row: i64,
    noted: Instant,
    /// Where it is among those that came with it.
    nth: usize,
    /// Once it was drawn.
    room: Option<Room>,
}

impl Arrivals {
    /// The list catches up until what this gives is let go of.
    #[must_use]
    pub(super) fn catch_up(&self) -> Rc<()> {
        self.catching_up.clone()
    }

    pub(super) fn catches_up(&self) -> bool {
        Rc::strong_count(&self.catching_up) > 1
    }

    /// These came at the end of the list, which is in view.
    pub(super) fn came(&mut self, rows: Vec<i64>) {
        let now = time();
        self.rows
            .retain(|came| now.saturating_duration_since(came.noted) < SEEN_WITHIN);
        // What came before, and wasn't drawn yet, is seen to come with them.
        let waiting = self.rows.iter().filter(|came| came.room.is_none()).count();
        if waiting + rows.len() > MOST_SETTLING || self.catches_up() {
            self.rows.retain(|came| came.room.is_some());
            return;
        }
        let rows = rows.into_iter().enumerate().map(|(ix, row)| Arrival {
            row,
            noted: now,
            nth: waiting + ix,
            room: None,
        });
        self.rows.extend(rows);
    }

    /// Whether `row` just came, and wasn't drawn yet.
    pub(super) fn is_new(&self, row: i64) -> bool {
        (self.rows.iter()).any(|came| came.row == row && came.room.is_none())
    }

    /// `row` is where it belongs at once.
    pub(super) fn stands(&mut self, row: i64) {
        self.rows.retain(|came| came.row != row);
    }

    /// The room that `row` comes in, until it's there.
    pub(super) fn room(&mut self, row: i64, now: Instant) -> Option<Room> {
        let came = self.rows.iter_mut().find(|came| came.row == row)?;
        let seen = time().saturating_duration_since(came.noted) < SEEN_WITHIN;
        let begins = now + NEXT * came.nth as u32;
        let room = match &came.room {
            Some(room) => Some(room.clone()),
            None => seen.then(|| Room::opens(begins, begins + SHOWS_AFTER)),
        };
        came.room = room.filter(|room| room.moves(now));
        if came.room.is_none() {
            self.stands(row);
            return None;
        }
        came.room.clone()
    }
}
