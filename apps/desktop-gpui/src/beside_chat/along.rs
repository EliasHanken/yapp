//! The picture on a card comes along to the page, if that shows the same one: it's drawn over the
//! box all the way, and the page leaves its place empty until it's there.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Global, ImageSource, IntoElement, Pixels, Styled as _, canvas, point, px, size,
};
use yapp_domain::DocPictureId;

use super::way::{Way, from_to};

/// The picture on a card.
#[derive(Clone)]
pub(crate) struct Pictured {
    pub id: DocPictureId,
    pub image: ImageSource,
    /// All of it, from the card's corner. What's under the card's edge is cut off there.
    pub at: Bounds<Pixels>,
    /// Its corners at the top, as round as the card's.
    pub round: Pixels,
    /// How much at the card's foot isn't the picture's.
    pub foot: Pixels,
}

/// Which picture comes along, and where the page has its place for it.
#[derive(Clone, Copy)]
struct Awaited {
    id: DocPictureId,
    at: Option<Bounds<Pixels>>,
}

/// What a page's pictures and the one on its way know of each other.
#[derive(Clone, Default)]
pub(crate) struct Landing(Rc<Cell<Option<Awaited>>>);

impl Global for Landing {}

impl Landing {
    pub(crate) fn of(cx: &mut App) -> Self {
        cx.default_global::<Landing>().clone()
    }

    /// Call with each draw, before the page is drawn.
    pub(super) fn awaits(&self, id: Option<DocPictureId>) {
        self.0.set(id.map(|id| Awaited { id, at: None }));
    }

    /// Whether this one is on its way, and only its place is on the page.
    pub(crate) fn is_empty_for(&self, id: DocPictureId) -> bool {
        self.0.get().is_some_and(|awaited| awaited.id == id)
    }

    /// Lies over the place of picture `id`, and says where that is.
    pub(crate) fn place_of(&self, id: DocPictureId) -> impl IntoElement + use<> {
        let landing = self.0.clone();
        let tell = move |at: Bounds<Pixels>, _: &mut gpui::Window, _: &mut App| {
            if landing.get().is_some_and(|awaited| awaited.id == id) {
                landing.set(Some(Awaited { id, at: Some(at) }));
            }
        };
        canvas(tell, |_, _, _, _| {}).absolute().inset_0()
    }

    fn at(&self) -> Option<Bounds<Pixels>> {
        self.0.get()?.at
    }
}

/// Where a picture is on its way, and how much of it is seen.
pub(super) struct Flies {
    pub at: Bounds<Pixels>,
    /// Its corners at the top, and those at its foot, which the card's edge cut off.
    pub round: (Pixels, Pixels),
    pub shows: f32,
}

/// The page begins about so far down, and a picture on it so far in.
const DOWN: f32 = 84.0;
const IN: f32 = 30.0;

/// Where a page is likely to have it, until that's known.
fn likely(picture: &Pictured, place: Bounds<Pixels>) -> Bounds<Pixels> {
    let wide = (place.size.width - px(2.0 * IN)).max(px(1.0));
    let high = wide * (picture.at.size.height / picture.at.size.width.max(px(1.0)));
    Bounds::new(place.origin + point(px(IN), px(DOWN)), size(wide, high))
}

/// `picture` of a card at `card`, `there` of the way to `place`. The page there is carried by
/// `carried` for now, and its pictures' corners are `page_round`.
pub(super) fn flies(
    picture: &Pictured,
    card: Bounds<Pixels>,
    place: Bounds<Pixels>,
    carried: gpui::Point<Pixels>,
    (there, page_round): (f32, Pixels),
    (way, landing): (&Way, &Landing),
) -> Flies {
    let lands = landing.at().map(|at| at - carried);
    // Scrolled away, it isn't on the page for the eye.
    let lands = lands.filter(|at| at.intersects(&place));
    let guess = likely(picture, place);
    let goal = lands.map(|at| from_to(guess, at, way.knows_goal(there)));
    let begins = picture.at + card.origin;
    let mixed = |on_card: Pixels| on_card + (page_round - on_card) * there.clamp(0.0, 1.0);
    Flies {
        at: from_to(begins, goal.unwrap_or(guess), there),
        round: (mixed(picture.round), mixed(px(0.0))),
        shows: match lands {
            Some(_) => 1.0,
            // The page has no place for it: it goes before it's there.
            None => 1.0 - ((there - 0.5) / 0.4).clamp(0.0, 1.0),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use gpui::{RenderImage, bounds};

    use super::super::cards::Card;
    use super::*;

    fn at(x: f32, y: f32, wide: f32, high: f32) -> Bounds<Pixels> {
        bounds(point(px(x), px(y)), size(px(wide), px(high)))
    }

    struct Fx {
        picture: Pictured,
        way: Way,
        landing: Landing,
    }

    impl Fx {
        fn new() -> Self {
            let id = DocPictureId::new();
            let image = RenderImage::new(Vec::<image::Frame>::new());
            let landing = Landing::default();
            landing.awaits(Some(id));
            Fx {
                picture: Pictured {
                    id,
                    image: std::sync::Arc::new(image).into(),
                    at: at(0.0, 0.0, 300.0, 150.0),
                    round: px(20.0),
                    foot: px(56.0),
                },
                way: Way::new(Card::Thread(1), Instant::now()),
                landing,
            }
        }

        fn page_has_it(&self, at: Bounds<Pixels>) {
            let id = self.picture.id;
            self.landing.0.set(Some(Awaited { id, at: Some(at) }));
        }

        fn is(&self, there: f32) -> Flies {
            let (card, place) = (at(40.0, 300.0, 300.0, 206.0), at(800.0, 0.0, 400.0, 700.0));
            let carried = gpui::Point::default();
            let to = (&self.way, &self.landing);
            flies(&self.picture, card, place, carried, (there, px(8.0)), to)
        }
    }

    #[test]
    fn it_goes_from_the_card_to_its_place_on_the_page() {
        let f = Fx::new();
        f.page_has_it(at(820.0, 160.0, 360.0, 180.0));
        assert_eq!(f.is(0.0).at, at(40.0, 300.0, 300.0, 150.0));
        assert_eq!(f.is(1.0).at, at(820.0, 160.0, 360.0, 180.0));
        assert_eq!(f.is(0.7).shows, 1.0);
        assert_eq!(f.is(0.0).round, (px(20.0), px(0.0)));
        assert_eq!(f.is(1.0).round, (px(8.0), px(8.0)));
    }

    #[test]
    fn a_page_that_comes_late_doesnt_make_it_jump() {
        let f = Fx::new();
        let before = f.is(0.6).at;
        f.page_has_it(at(820.0, 400.0, 360.0, 180.0));
        assert_eq!(f.is(0.6).at, before);
        assert_eq!(f.is(1.0).at, at(820.0, 400.0, 360.0, 180.0));
    }

    #[test]
    fn it_goes_out_if_the_page_doesnt_show_it() {
        let f = Fx::new();
        assert_eq!(f.is(0.3).shows, 1.0);
        assert_eq!(f.is(1.0).shows, 0.0);
        f.page_has_it(at(820.0, 900.0, 360.0, 180.0));
        assert_eq!(f.is(1.0).shows, 0.0, "it's further down");
    }

    #[test]
    fn only_the_one_on_its_way_leaves_its_place_empty() {
        let f = Fx::new();
        assert!(f.landing.is_empty_for(f.picture.id));
        assert!(!f.landing.is_empty_for(DocPictureId::new()));
        f.landing.awaits(None);
        assert!(!f.landing.is_empty_for(f.picture.id));
    }
}
