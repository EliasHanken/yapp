//! A card over what it belongs to, such as the actions over the message box: as high as it wants,
//! or as there's room for in the window.

use gpui::{
    AvailableSpace, Bounds, Div, IntoElement, Pixels, Stateful, Styled as _, Window, canvas, point,
    px, size,
};

use crate::theme::Theme;

/// What stays free over the card, and between it and what it belongs to.
fn margin() -> Pixels {
    Theme::space(2)
}

/// The least height it gets. With less room over what it belongs to, such as a long message
/// being written, it goes down over that.
const LEAST: f32 = 240.0;

/// How high a card may be over something that begins at `top`, in a window this high.
fn room_over(top: Pixels, window: Pixels) -> Pixels {
    (top - margin() * 2.0)
        .max(px(LEAST))
        .min(window - margin() * 2.0)
}

/// `card` over what this is drawn in, which must be `relative`, and as wide. The card is a
/// column, and something in it shrinks. Where there's how much room is known only once the
/// window has been laid out.
pub(crate) fn above(card: Stateful<Div>) -> impl IntoElement {
    canvas(
        move |under: Bounds<Pixels>, window: &mut Window, cx| {
            let room = room_over(under.top(), window.viewport_size().height);
            let mut card = card.w(under.size.width).max_h(room).into_any_element();
            let free = size(
                AvailableSpace::Definite(under.size.width),
                AvailableSpace::MinContent,
            );
            let its = card.layout_as_root(free, window, cx);
            let top = (under.top() - margin() - its.height).max(margin());
            card.prepaint_at(point(under.left(), top), window, cx);
            card
        },
        |_, mut card, window, cx| card.paint(window, cx),
    )
    .absolute()
    .top_0()
    .left_0()
    .right_0()
    .bottom_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_has_the_room_over_what_it_belongs_to() {
        assert_eq!(room_over(px(700.0), px(800.0)), px(684.0));
    }

    #[test]
    fn over_a_long_message_it_goes_down_over_it_but_never_out_of_the_window() {
        assert_eq!(room_over(px(100.0), px(400.0)), px(LEAST));
        assert_eq!(room_over(px(100.0), px(200.0)), px(184.0));
    }
}
