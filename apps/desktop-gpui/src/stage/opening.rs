//! The way between a call's strip and its stage: the strip opens into the stage, and the chat
//! under it makes way. Faces grow out of their place in the strip into their tiles, and you out
//! of the button you joined with. Leaving is the same backwards, and quicker. Only what's drawn
//! is on its way: what you can press is the new one from the first frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, Div, IntoElement, ParentElement as _, Pixels, SharedString, Size, Stateful,
    Styled as _, Window, canvas, div, point, prelude::FluentBuilder as _, px, size,
};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::VoiceStateDto;

use super::TileId;
use super::tile_size::{STAGE_MIN, TileSize, chat_floor};
use crate::first_day::nobody_yet;
use crate::motion::{MAKES_ROOM, Moving, ROOM, between};
use crate::theme::Theme;

#[cfg(test)]
mod tests;

/// How high the strip is until it was drawn once.
const STRIP: f32 = 54.0;
/// The line under it, which isn't in what's measured.
const LINE: f32 = 1.0;
/// What of the stage isn't tiles, until it stood once: the air round them and their controls.
const AROUND: f32 = 83.0;
/// A face without a place in the strip begins this much smaller than its tile.
const FROM: f32 = 0.9;

/// The way is told in so many points, about as far as the stage grows: so it ends on the point,
/// and not where a share of it is near enough.
const FAR: f32 = 500.0;

/// What the strip has a place for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum InStrip {
    /// All of it.
    Strip,
    /// What it says.
    Words,
    /// Someone's face, or the button you join with for you.
    Person(UserId),
}

/// Where everything in the strip was drawn last, in the window.
type Places = Rc<RefCell<HashMap<InStrip, Bounds<Pixels>>>>;

pub(super) struct Opening {
    /// Whose stage was drawn last; none when there was no stage.
    channel: Option<ChannelId>,
    /// How much of it is open: 0 as a strip, [`FAR`] as the stage.
    way: Moving,
    /// It has all the room there is, and not its own height.
    fills: bool,
    /// As of this draw.
    now: Instant,
    places: Places,
    /// What the strip said last; none where it said what comes of joining.
    words: Option<SharedString>,
    /// Who was on the open stage last: they go back into the strip, also when nobody's left.
    people: Vec<VoiceStateDto>,
    /// How high it is when it's open, and how much of that isn't tiles.
    high: f32,
    around: f32,
}

impl Opening {
    pub(super) fn new(now: Instant) -> Self {
        Opening {
            channel: None,
            way: Moving::points(0.0, now),
            fills: false,
            now,
            places: Places::default(),
            words: None,
            people: Vec::new(),
            high: STAGE_MIN,
            around: AROUND,
        }
    }

    /// There's no stage, or something large is in its place: the next one stands at once.
    pub(super) fn away(&mut self) {
        self.channel = None;
        self.people.clear();
    }

    /// `channel`'s call is drawn `open`, or as a strip, with `people` in it. How much of it is
    /// open while that's on its way. Coming to a channel isn't opening its call.
    pub(super) fn follow(
        &mut self,
        channel: ChannelId,
        open: bool,
        people: &[VoiceStateDto],
        fills: bool,
        still: bool,
        now: Instant,
    ) -> Option<f32> {
        self.now = now;
        let elsewhere = self.channel.replace(channel) != Some(channel);
        let filled = std::mem::replace(&mut self.fills, fills);
        let goal = if open { FAR } else { 0.0 };
        if elsewhere || still || fills || filled {
            self.way.stand(goal, now);
        } else if self.way.goal() != goal {
            let by = if open { MAKES_ROOM } else { ROOM };
            self.way.go(goal, by, now);
        }
        let moves = self.way.moves(now);
        if open {
            self.people = people.to_vec();
        } else if !moves {
            self.people.clear();
        }
        moves.then(|| self.at())
    }

    /// How much of it is open.
    fn at(&self) -> f32 {
        (self.way.at(self.now) / FAR).clamp(0.0, 1.0)
    }

    pub(super) fn moves(&self) -> bool {
        self.way.moves(self.now)
    }

    /// Whether it's on its way back into the strip.
    pub(super) fn goes_back(&self) -> bool {
        self.moves() && self.way.goal() == 0.0
    }

    /// Who goes back into the strip.
    pub(super) fn leaving(&self) -> Vec<VoiceStateDto> {
        self.people.clone()
    }

    /// What the strip says; none for what comes of joining.
    pub(super) fn says(&mut self, words: Option<SharedString>) {
        self.words = words;
    }

    /// Finds out where `what` is: a child of it.
    pub(super) fn place_of(&self, what: InStrip) -> impl IntoElement + use<> {
        let places = self.places.clone();
        let tell = move |at, _: &mut Window, _: &mut App| {
            places.borrow_mut().insert(what, at);
        };
        canvas(tell, |_, _, _, _| {}).absolute().inset_0()
    }

    /// Where `what` was in the strip, from the strip's corner.
    fn within(&self, what: InStrip) -> Option<Bounds<Pixels>> {
        let places = self.places.borrow();
        let strip = places.get(&InStrip::Strip)?.origin;
        let at = places.get(&what)?;
        Some(Bounds::new(at.origin - strip, at.size))
    }

    /// `stage`, which asks for `high` in a window `tall` high, as high as it is by now.
    pub(super) fn sized(&mut self, stage: Stateful<Div>, high: f32, tall: f32) -> Stateful<Div> {
        let strip = self.places.borrow().get(&InStrip::Strip).copied();
        // It gets no more than the chat's floor leaves it.
        let top = strip.map_or(0.0, |strip| f32::from(strip.top()));
        self.high = high.min(tall - top - chat_floor(tall)).max(STAGE_MIN);
        if !self.moves() {
            return stage;
        }
        let strip = strip.map_or(STRIP, |strip| f32::from(strip.size.height) + LINE);
        let now = px(between(strip, self.high, self.at()));
        stage.h(now).min_h(now.min(px(STAGE_MIN))).overflow_hidden()
    }

    /// What the strip said, going where it stood.
    pub(super) fn words_go(&self, t: &Theme) -> Option<Div> {
        let at = self.within(InStrip::Words)?;
        let left = shown_in_strip(self.at());
        (left > 0.0).then(|| {
            div()
                .absolute()
                .left(at.left())
                .top(at.top())
                .opacity(left)
                .map(|d| match &self.words {
                    Some(words) => d
                        .whitespace_nowrap()
                        .text_size(px(t.size.small))
                        .text_color(t.colors.muted)
                        .child(words.clone()),
                    None => d.w(at.size.width).child(nobody_yet(t)),
                })
        })
    }

    /// The room its tiles have once it's open, which has `room` for them now.
    pub(super) fn room(&mut self, room: Size<Pixels>) -> Size<Pixels> {
        if self.fills {
            return room;
        }
        if !self.moves() {
            self.around = self.high - f32::from(room.height);
            return room;
        }
        size(room.width, px((self.high - self.around).max(0.0)))
    }

    /// The left and top of the tile `id`, its size, and how much of it is seen, where it goes to
    /// `place` with `size`.
    pub(super) fn tile(
        &self,
        id: TileId,
        place: (f32, f32),
        size: TileSize,
    ) -> ((f32, f32), TileSize, f32) {
        if !self.moves() {
            return (place, size, 1.0);
        }
        let at = self.at();
        // The tiles begin inside the stage's own air.
        let air = point(Theme::space(4), Theme::space(4));
        let from = match id {
            TileId::Person(user) => self.within(InStrip::Person(user)),
            TileId::Share(_) | TileId::Terminal(_) | TileId::Game(_) => None,
        };
        let (left, top, wide, high) = match from {
            Some(from) => {
                let corner = from.origin - air;
                let size = from.size;
                (
                    corner.x.into(),
                    corner.y.into(),
                    size.width.into(),
                    size.height.into(),
                )
            }
            None => {
                let (wide, high) = (size.width * FROM, size.height * FROM);
                let left = place.0 + (size.width - wide) / 2.0;
                (left, place.1 + (size.height - high) / 2.0, wide, high)
            }
        };
        let size = TileSize {
            width: between(wide, size.width, at),
            height: between(high, size.height, at),
        };
        let place = (between(left, place.0, at), between(top, place.1, at));
        (place, size, (at * 3.0).min(1.0))
    }
}

/// How much of the strip's own is seen while so much of the stage is open.
pub(super) fn shown_in_strip(open: f32) -> f32 {
    (1.0 - open * 3.0).clamp(0.0, 1.0)
}

/// And of the stage's controls.
pub(super) fn shown_on_stage(open: f32) -> f32 {
    (open * 2.0 - 1.0).clamp(0.0, 1.0)
}
