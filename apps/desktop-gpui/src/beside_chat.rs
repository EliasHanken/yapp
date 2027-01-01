//! The place beside the chat, and how what lies in the chat gets there: a card grows from where it
//! lies into its page, one shape all the way, and goes back into it. In a narrow window the page
//! has the chat's place, and comes from the card all the same.
//!
//! Whoever opens something there does as always. What's open is looked at with each draw
//! ([`BesideChat::follow`]), and what it came from is known by its [`Card`]. Only the picture is on
//! its way: what's open has the keys, and counts, from the first frame.

mod along;
mod cards;
mod growing;
mod picture;
mod place;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
pub(crate) mod tests;
mod way;

use std::time::Instant;

use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StyleRefinement, Styled as _, Window, div, px,
};
use yapp_domain::{AttachmentId, ChannelId, DocPictureId};

pub(crate) use self::along::Landing;
#[cfg(feature = "drawing-bench")]
pub(crate) use self::along::Pictured;
pub(crate) use self::cards::{Card, Cards, Face, Left, Line};
use self::growing::{Growing, Inside, page_shows};
pub(crate) use self::picture::ViewerIs;
use self::way::Way;
use crate::composer::ComposeTarget;
use crate::motion::{GOES_BACK, MAKES_ROOM, Moving};
use crate::sections::place;
use crate::shell::Shell;
use crate::ui::sheet;

/// What's beside the chat, and what's on its way there or back.
pub(crate) struct BesideChat {
    pub(crate) cards: Cards,
    /// The keys go to the open page's card as it closes: its button has this.
    pub(crate) card_keys: FocusHandle,
    /// The card that was opened last: it has `card_keys`.
    last: Option<Card>,
    /// The keys went to it, and the chat isn't drawn yet: it may be gone from there.
    looks_for_card: bool,
    /// Whether a call was in view at the last draw.
    call_in_view: bool,
    landing: Landing,
    channel: Option<ChannelId>,
    open: Option<Way>,
    /// What was there, going back.
    leaves: Option<Way>,
    /// A picture on its way to the viewer, or back.
    picture: Option<picture::Picture>,
    /// How much of its width the chat has given.
    room: Moving,
    /// How wide the place is, if there's one beside the chat.
    width: Option<f32>,
    /// As of this draw.
    now: Instant,
}

impl BesideChat {
    pub(crate) fn new(cx: &mut Context<Shell>) -> Self {
        let now = cx.background_executor().now();
        Self::at(cx.focus_handle(), Landing::of(cx), now)
    }

    fn at(card_keys: FocusHandle, landing: Landing, now: Instant) -> Self {
        BesideChat {
            card_keys,
            cards: Cards::default(),
            last: None,
            looks_for_card: false,
            call_in_view: false,
            landing,
            channel: None,
            open: None,
            leaves: None,
            picture: None,
            room: Moving::points(0.0, now),
            width: None,
            now,
        }
    }

    /// In `channel`, what came from this card is `open` now, or nothing is, and it takes so much
    /// `room` from the chat. Coming to a channel that has something open isn't opening it.
    pub(crate) fn follow(
        &mut self,
        channel: Option<ChannelId>,
        open: Option<Card>,
        room: f32,
        still: bool,
        now: Instant,
    ) {
        self.now = now;
        let elsewhere = std::mem::replace(&mut self.channel, channel) != channel;
        let changed = self.open.as_ref().map(|way| &way.card) != open.as_ref();
        if open.is_some() {
            self.width = (room > 0.0).then_some(room);
        }
        if changed {
            self.turn(open, now);
        }
        if room != self.room.goal() {
            match changed {
                true if room > self.room.goal() => self.room.go(room, MAKES_ROOM, now),
                true => self.room.go(room, GOES_BACK, now),
                // The window is another size: then all of it is there at once.
                false => {
                    self.room.stand(room, now);
                    if let Some(way) = &mut self.open {
                        way.stand(1.0, now);
                    }
                }
            }
        }
        if elsewhere || still {
            (self.leaves, self.picture) = (None, None);
            self.room.stand(room, now);
            if let Some(way) = &mut self.open {
                way.stand(1.0, now);
            }
        }
        if self.leaves.take_if(|way| !way.moves(now)).is_some() && self.open.is_none() {
            // Nothing goes its way alone.
            self.room.stand(room, now);
        }
        self.picture.take_if(|picture| !picture.moves(now));
    }

    fn turn(&mut self, open: Option<Card>, now: Instant) {
        let was = self.open.take();
        self.last = open.clone().or_else(|| self.last.take());
        self.open = open.map(|card| {
            // One that's still on its way back turns round.
            let same = self.leaves.take_if(|way| way.card == card);
            let mut way = same.unwrap_or_else(|| Way::new(card, now));
            way.opens(now);
            way
        });
        if let Some(mut was) = was {
            was.goes_back(&self.cards, now);
            self.leaves = Some(was);
        }
    }

    /// What of `card` is in the chat while it's open, or on its way there or back.
    pub(crate) fn left_of(&self, card: &Card) -> Left {
        if let Some(way) = self.open.as_ref().filter(|way| way.card == *card) {
            return Left::Outline(page_shows(way.at(self.now)));
        }
        match self.leaves.iter().any(|way| way.card == *card) {
            true => Left::Outline(0.0),
            false => Left::All,
        }
    }

    /// The picture that's on its way between a card and its page.
    fn picture_along(&self) -> Option<DocPictureId> {
        let way = self.open.as_ref().or(self.leaves.as_ref())?;
        let card = way.moves(self.now).then(|| way.card_is(&self.cards))??;
        card.face.picture.map(|picture| picture.id)
    }

    /// Whether the picture `id` has left `pane` for the viewer, or isn't back yet.
    pub(crate) fn has_picture(&self, id: AttachmentId, pane: ComposeTarget) -> bool {
        let card = Card::Picture(id, pane);
        self.picture.iter().any(|picture| picture.is_of(&card))
    }

    /// Whether the keys go to `card` as its page closes.
    pub(crate) fn has_keys(&self, card: &Card) -> bool {
        self.last.as_ref() == Some(card)
    }

    /// Whether `card` is open.
    pub(crate) fn is_open(&self, card: &Card) -> bool {
        self.open.as_ref().is_some_and(|way| way.card == *card)
    }

    /// Whether anything is on its way, so that the chat shows under it in a narrow window too.
    pub(crate) fn moves(&self) -> bool {
        let open = self.open.iter().any(|way| way.moves(self.now));
        open || self.leaves.is_some() || self.picture.is_some() || self.room.moves(self.now)
    }

    fn has_one(&self) -> bool {
        self.open.is_some() || self.leaves.is_some()
    }

    /// Whether it has the chat's place, or goes back from there.
    pub(crate) fn is_over_the_chat(&self) -> bool {
        self.has_one() && self.width.is_none()
    }

    /// How much of its width the chat has given by now.
    pub(crate) fn room(&self) -> f32 {
        self.room.at(self.now).max(0.0)
    }
}

impl Shell {
    /// What's opened beside the chat, in the room that the chat gives it, with the details under
    /// what goes back from there; nothing at rest without one, or where it has the chat's place.
    pub(crate) fn render_side(&mut self, window: &mut Window) -> Option<AnyElement> {
        let wide = self.beside.width.filter(|_| self.beside.has_one())?;
        let side = |width: f32| div().absolute().right_0().top_0().h_full().w(px(width));
        let around = px(sheet::AROUND);
        let leaves = self.beside.leaves.as_ref();
        let keeps = leaves.is_some_and(|way| self.has_page_of(&way.card));
        let shows_details = self.beside.open.is_none() && !keeps;
        let details = (shows_details && self.details_width() > 0.0).then(|| {
            let all = StyleRefinement::default().size_full();
            let details = place(&self.sections.side, all, window);
            side(self.details_width()).py(around).child(details)
        });
        let page = self.render_beside_chat(window)?;
        let room = div().relative().flex_none().h_full();
        let room = room.w(px(self.beside.room()));
        let page = side(wide).py(around).pr(around).child(page);
        Some(room.children(details).child(page).into_any_element())
    }

    /// What's open beside the chat and what's going back from there, to lie in the place it has.
    pub(crate) fn render_beside_chat(&mut self, window: &mut Window) -> Option<AnyElement> {
        let (now, t) = (self.beside.now, self.theme);
        let side = self.sections.side.clone();
        self.beside.landing.awaits(self.beside.picture_along());
        let growing = |way: &Way, inside| Growing {
            way: way.clone(),
            cards: self.beside.cards.clone(),
            landing: self.beside.landing.clone(),
            inside,
            now,
            theme: t,
        };
        let page = |shows: Option<f32>| {
            let page = div().id("beside-page").size_full().flex().flex_col();
            match shows {
                // Kept from one draw to the next, it can't be faded.
                Some(shows) => page.opacity(shows).child(side.clone()),
                None => {
                    let all = StyleRefinement::default().size_full();
                    page.child(place(&side, all, window))
                }
            }
        };
        let open = self.beside.open.as_ref().map(|way| match way.moves(now) {
            true => {
                let page = page(Some(page_shows(way.at(now))));
                growing(way, Some(Inside::Page(page.into_any_element()))).into_any_element()
            }
            false => sheet::sheet(div(), &t)
                .size_full()
                .child(page(None))
                .children(sheet::corners(&t))
                .into_any_element(),
        });
        // A screen reader has heard that it's closed. Two can't be drawn from the one view.
        let has_room = open.is_none() && !window.is_a11y_active();
        let leaves = self.beside.leaves.as_ref().map(|way| {
            let page = (has_room && self.has_page_of(&way.card)).then(|| {
                let page = page(Some(page_shows(way.at(now))));
                // Nothing on it can be pressed any more.
                let page = page.relative().child(div().absolute().inset_0().occlude());
                Inside::Page(page.into_any_element())
            });
            growing(way, page)
        });
        // What leaves is drawn first: what opens goes over it.
        let leaves = leaves.map(|way| div().absolute().inset_0().child(way));
        let open = open.map(|open| div().absolute().inset_0().occlude().child(open));
        let both = leaves.into_iter().chain(open).collect::<Vec<_>>();
        (!both.is_empty()).then(|| {
            div()
                .relative()
                .size_full()
                .children(both)
                .into_any_element()
        })
    }
}
