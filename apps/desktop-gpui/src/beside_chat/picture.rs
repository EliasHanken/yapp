//! A picture in the chat grows into the one in the viewer and goes back: the same picture all the
//! way. Round it the viewer comes and goes.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Context, IntoElement as _, ParentElement as _, Pixels, Styled as _,
    StyledImage as _, div, img, px,
};

use super::BesideChat;
use super::cards::Card;
use super::growing::{Growing, Inside};
use super::way::Way;
use crate::shell::Shell;
use crate::theme::Theme;

/// A picture that's on its way.
pub(super) struct Picture {
    way: Way,
    path: PathBuf,
    /// Where the viewer has it, in the window.
    place: Bounds<Pixels>,
    goes_back: bool,
}

impl Picture {
    pub(super) fn is_of(&self, card: &Card) -> bool {
        self.way.card == *card
    }

    pub(super) fn moves(&self, now: Instant) -> bool {
        self.way.moves(now)
    }
}

/// How the viewer is drawn now.
pub(crate) struct ViewerIs {
    /// How much is seen of what's round the picture.
    pub shows: f32,
    /// The picture, while it's on its way: then the viewer has none of its own.
    pub picture: Option<AnyElement>,
}

impl BesideChat {
    /// The open viewer has this picture, there. One that grows into another, or to where it was
    /// before you zoomed, goes no further.
    pub(crate) fn viewer_shows(&mut self, shown: Option<(Card, Bounds<Pixels>)>) {
        let grows_there = |p: &Picture| {
            Some((&p.way.card, p.place)) == shown.as_ref().map(|(card, at)| (card, *at))
        };
        self.picture.take_if(|p| !p.goes_back && !grows_there(p));
    }
}

impl Shell {
    /// The viewer has just opened on the picture `card`, and has it at `place`.
    pub(crate) fn picture_opens(
        &mut self,
        card: Card,
        path: PathBuf,
        place: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if cx.reduce_motion() {
            return;
        }
        let now = cx.background_executor().now();
        let back = self.beside.picture.take();
        let mut way = match back {
            // It's still on its way back.
            Some(back) if back.is_of(&card) && back.way.moves(now) => back.way,
            _ => Way::new(card, now),
        };
        way.opens(now);
        self.beside.picture = Some(Picture {
            way,
            path,
            place,
            goes_back: false,
        });
    }

    /// The viewer has just closed on the picture `card`, which it had at `place`.
    pub(crate) fn picture_goes_back(
        &mut self,
        card: Card,
        path: PathBuf,
        place: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let opening = self.beside.picture.take();
        if cx.reduce_motion() {
            return;
        }
        let now = cx.background_executor().now();
        let mut way = match opening {
            Some(opening) if opening.is_of(&card) => opening.way,
            _ => {
                let mut there = Way::new(card, now);
                there.stand(1.0, now);
                there
            }
        };
        way.goes_back(&self.beside.cards, now);
        self.beside.picture = Some(Picture {
            way,
            path,
            place,
            goes_back: true,
        });
    }

    /// How the open viewer is drawn now.
    pub(crate) fn viewer_is(&self) -> ViewerIs {
        let now = self.beside.now;
        let picture = self.beside.picture.as_ref();
        match picture.filter(|p| !p.goes_back && p.moves(now)) {
            Some(picture) => ViewerIs {
                shows: picture.way.at(now).clamp(0.0, 1.0),
                picture: Some(self.render_picture_on_its_way(picture)),
            },
            None => ViewerIs {
                shows: 1.0,
                picture: None,
            },
        }
    }

    /// What's left of a viewer that has closed: its picture on the way back, and its dark going.
    /// Nothing of it can be pressed.
    pub(crate) fn render_closed_viewer(&self) -> Option<AnyElement> {
        let now = self.beside.now;
        let picture = self.beside.picture.as_ref();
        let picture = picture.filter(|p| p.goes_back && p.moves(now))?;
        let dark = Theme::load(true).colors.bg;
        let dark = dark.opacity(picture.way.at(now).clamp(0.0, 1.0));
        let on_its_way = self.render_picture_on_its_way(picture);
        let all = div().absolute().inset_0().bg(dark).child(on_its_way);
        Some(all.into_any_element())
    }

    fn render_picture_on_its_way(&self, picture: &Picture) -> AnyElement {
        let now = self.beside.now;
        let there = picture.way.at(now).clamp(0.0, 1.0);
        let card = picture.way.card_is(&self.beside.cards);
        let round = card.as_ref().map_or(px(0.0), |card| card.face.round);
        let shown = img(picture.path.clone())
            .size_full()
            .object_fit(gpui::ObjectFit::Fill)
            .rounded(round * (1.0 - there))
            // One whose place in the chat isn't in sight fades.
            .opacity(if card.is_some() { 1.0 } else { there });
        let Bounds { origin, size } = picture.place;
        div()
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(size.width)
            .h(size.height)
            .child(Growing {
                way: picture.way.clone(),
                cards: self.beside.cards.clone(),
                inside: Some(Inside::Picture(shown.into_any_element())),
                landing: self.beside.landing.clone(),
                now,
                theme: self.theme,
            })
            .into_any_element()
    }
}
