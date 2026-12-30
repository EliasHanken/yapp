//! The banner across a card's top: their picture and nothing on it. A photo fills it; a
//! see-through one stands whole on their colour; without one it's a drawn band.

use gpui::{
    Div, ImageSource, InteractiveElement as _, ObjectFit, ParentElement as _, Styled as _,
    StyledImage as _, div, img, px,
};

use super::WIDTH;
use crate::avatar::{Banner, BannerRoom, Fit, Paint};
use crate::theme::Theme;

/// How tall the banner is.
const HEIGHT: f32 = 124.0;
/// How far a see-through picture keeps from the banner's edges.
const MARGIN: f32 = 9.0;

/// The room a banner is made for: inside the card's hairline.
pub const ROOM: BannerRoom = BannerRoom {
    width: WIDTH - 2.0,
    height: HEIGHT,
    margin: MARGIN,
};

/// `picture` as a card's banner, or the drawn band in `paint` without one.
pub fn banner(picture: Option<&Banner>, paint: Paint, t: &Theme) -> Div {
    // GPUI clips to a plain rectangle, so what's drawn at the top has the card's corners
    // itself.
    let top = px(t.radius.xl - 1.0);
    let ground = div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(HEIGHT))
        .rounded_t(top)
        .overflow_hidden()
        .bg(paint.shade(0.45, 0.62, 1.0));
    let Some(Banner { picture, fit }) = picture else {
        return ground
            .debug_selector(|| "banner-drawn".to_owned())
            .children(scene(paint));
    };
    if *fit == Fit::Coming {
        return ground
            .bg(t.colors.hover)
            .debug_selector(|| "banner-coming".to_owned());
    }
    let picture = img(ImageSource::Render(picture.clone())).size_full();
    match fit {
        Fit::Coming | Fit::Whole => ground
            .p(px(MARGIN))
            .debug_selector(|| "banner-whole".to_owned())
            .child(picture.object_fit(ObjectFit::Contain)),
        Fit::Filled => ground
            .debug_selector(|| "banner-filled".to_owned())
            .child(picture.rounded_t(top).object_fit(ObjectFit::Fill)),
    }
}

/// A quiet scene in shades of `paint`, a sun over two hills, so a card without a banner
/// picture never looks empty.
fn scene(paint: Paint) -> [Div; 3] {
    let disc = |size: f32, color| {
        let across = px(HEIGHT * size);
        div().absolute().size(across).rounded_full().bg(color)
    };
    [
        disc(0.3, paint.shade(0.7, 0.86, 0.9))
            .top(px(HEIGHT * 0.14))
            .right(px(HEIGHT * 0.36)),
        disc(1.9, paint.shade(0.42, 0.52, 1.0))
            .top(px(HEIGHT * 0.5))
            .left(px(-HEIGHT * 0.5)),
        disc(2.2, paint.shade(0.42, 0.44, 1.0))
            .top(px(HEIGHT * 0.66))
            .right(px(-HEIGHT * 0.7)),
    ]
}
