//! Draws one thing that is a card, or a page, or on its way from one to the other.

use std::time::Instant;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, BoxShadow, ContentMask, Element, ElementId,
    GlobalElementId, Hsla, InspectorElementId, IntoElement as _, LayoutId, ObjectFit,
    ParentElement as _, Pixels, Styled as _, StyledImage as _, Window, div, img, px, quad,
    relative, size,
};

use super::along::{Flies, Landing, flies};
use super::cards::{Cards, Face, Lies};
use super::way::{Way, on_the_way};
use crate::motion::mix;
use crate::theme::Theme;

/// The card's words are gone when it's so far, and only then does what's on the page come: never
/// two that fade over each other.
const WORDS_GONE: f32 = 0.5;

/// How much of what's on the page is seen `there` of the way.
pub(super) fn page_shows(there: f32) -> f32 {
    ((there - WORDS_GONE) / (1.0 - WORDS_GONE)).clamp(0.0, 1.0)
}

fn words_show(there: f32) -> f32 {
    (1.0 - there / WORDS_GONE).clamp(0.0, 1.0)
}

/// How what's in the box goes with it.
pub(super) enum Inside {
    /// Laid out as in its place from the first frame, and carried along by the box's corner.
    Page(AnyElement),
    /// As large as the box.
    Picture(AnyElement),
}

pub(super) struct Growing {
    pub way: Way,
    pub cards: Cards,
    pub inside: Option<Inside>,
    pub landing: Landing,
    pub now: Instant,
    pub theme: Theme,
}

pub(super) struct Ready {
    at: Bounds<Pixels>,
    there: f32,
    face: Option<Face>,
    words: Option<AnyElement>,
    /// Where it goes.
    place: Bounds<Pixels>,
    along: Option<AnyElement>,
}

impl Ready {
    /// The box without what's left of the card's foot.
    fn without_foot(&self) -> Bounds<Pixels> {
        let picture = self.face.as_ref().and_then(|face| face.picture.as_ref());
        let foot = picture.map_or(px(0.0), |picture| picture.foot);
        let mut at = self.at;
        at.size.height -= foot * (1.0 - self.there.clamp(0.0, 1.0));
        at
    }
}

impl Growing {
    fn words(&self, face: &Face, there: f32) -> Option<AnyElement> {
        let draws = face.draws.as_ref()?;
        let shows = words_show(there);
        (shows > 0.0).then(|| {
            let words = div().size_full().opacity(shows).child(draws());
            words.into_any_element()
        })
    }

    /// The card's picture, drawn where it is now, and what of it the box uncovers.
    fn along(&self, face: &Face, card: &Lies, ready: &Ready) -> Option<(AnyElement, Flies)> {
        let picture = face.picture.as_ref()?;
        let way = (&self.way, &self.landing);
        let flies = flies(
            picture,
            card.whole,
            ready.place,
            ready.at.origin - ready.place.origin,
            (ready.there, px(self.theme.radius.md)),
            way,
        );
        let shown = img(picture.image.clone())
            .size_full()
            .object_fit(ObjectFit::Fill)
            .rounded_t(flies.round.0)
            .rounded_b(flies.round.1)
            .opacity(flies.shows);
        Some((shown.into_any_element(), flies))
    }

    fn paint_box(&self, ready: &Ready, window: &mut Window) {
        let (at, there) = (ready.at, ready.there.clamp(0.0, 1.0));
        let t = &self.theme;
        let page = px(t.radius.lg);
        let (fill, round) = match &ready.face {
            Some(face) => (
                // The chat never shows through it.
                mix(t.colors.bg.blend(face.fill), t.colors.bg, there),
                face.round + (page - face.round) * there,
            ),
            None => (t.colors.bg.opacity(there), page),
        };
        let round = round.min(at.size.width / 2.0).min(at.size.height / 2.0);
        // It's lifted off the page while it's on its way.
        let lifted = 4.0 * there * (1.0 - there);
        let shadow = BoxShadow::new(px(0.0), px(12.0), gpui::black().opacity(0.35 * lifted));
        window.paint_drop_shadows(at, round.into(), &[shadow.blur_radius(px(36.0))]);
        let line: Hsla = t.colors.line.opacity(lifted.sqrt().min(1.0));
        window.paint_quad(quad(at, round, fill, px(1.0), line, Default::default()));
    }
}

impl Element for Growing {
    type RequestLayoutState = ();
    type PrepaintState = Ready;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = gpui::Style {
            size: size(relative(1.0).into(), relative(1.0).into()),
            ..Default::default()
        };
        let page = match &mut self.inside {
            Some(Inside::Page(page)) => Some(page.request_layout(window, cx)),
            _ => None,
        };
        (window.request_layout(style, page, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        place: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Ready {
        let there = self.way.at(self.now);
        let card = self.way.card_is(&self.cards);
        // Half a picture doesn't grow into a whole one.
        let lies = card.as_ref().map(|card| match &self.inside {
            Some(Inside::Picture(_)) => card.whole,
            _ => card.at,
        });
        let at = on_the_way(lies, place, there);
        let face = card.as_ref().map(|card| Face {
            round: card.face.round.min(card.at.size.height / 2.0),
            ..card.face.clone()
        });
        let mut words = face.as_ref().and_then(|face| self.words(face, there));
        if let (Some(words), Some(card)) = (&mut words, &card) {
            // What's under a picture stays at the box's foot.
            let room = match card.face.picture {
                Some(_) => at.size,
                None => card.at.size,
            };
            words.prepaint_as_root(at.origin, room.map(AvailableSpace::Definite), window, cx);
        }
        let mask = ContentMask { bounds: at };
        match &mut self.inside {
            Some(Inside::Page(page)) => window.with_content_mask(Some(mask), |window| {
                window.with_element_offset(at.origin - place.origin, |window| {
                    page.prepaint(window, cx);
                });
            }),
            Some(Inside::Picture(picture)) => {
                picture.prepaint_as_root(
                    at.origin,
                    at.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );
            }
            None => {}
        }
        let mut ready = Ready {
            at,
            there,
            face,
            words,
            place,
            along: None,
        };
        // Only now the page has said where its picture goes.
        if let (Some(face), Some(card)) = (&ready.face, &card)
            && let Some((mut picture, flies)) = self.along(face, card, &ready)
        {
            let room = flies.at.size.map(AvailableSpace::Definite);
            picture.prepaint_as_root(flies.at.origin, room, window, cx);
            ready.along = Some(picture);
        }
        ready
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        ready: &mut Ready,
        window: &mut Window,
        cx: &mut App,
    ) {
        #[cfg(test)]
        super::tests::SEEN.set(Some(ready.at));
        if let Some(Inside::Picture(picture)) = &mut self.inside {
            return picture.paint(window, cx);
        }
        self.paint_box(ready, window);
        let uncovered = Some(ContentMask {
            bounds: ready.without_foot(),
        });
        window.with_content_mask(Some(ContentMask { bounds: ready.at }), |window| {
            if let Some(Inside::Page(page)) = &mut self.inside {
                page.paint(window, cx);
            }
            if let Some(picture) = &mut ready.along {
                window.with_content_mask(uncovered, |window| picture.paint(window, cx));
            }
            if let Some(words) = &mut ready.words {
                words.paint(window, cx);
            }
        });
    }
}
