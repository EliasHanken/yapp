//! The page as a sheet on the window's ground: round at its corners, with room around it.
//! GPUI clips what's inside to straight edges only, so the ground is painted over the sheet's
//! corners last ([`corners`]), and whatever lies or scrolls under them looks cut round.

use gpui::{
    Bounds, Div, IntoElement, ListOffset, ListState, ParentElement as _, Pixels, Styled, canvas,
    div, fill, linear_color_stop, linear_gradient, point, px, size,
};

use crate::theme::Theme;

/// The room between two sheets, and between one and the window's edge.
pub(crate) const AROUND: f32 = 8.0;

/// `el` as a sheet. What's in it is the caller's, and [`corners`] are its last children.
pub(crate) fn sheet<D: Styled>(el: D, t: &Theme) -> D {
    el.relative().rounded(px(t.radius.lg)).bg(t.colors.bg)
}

/// The ground, painted over a sheet's four corners. The mouse doesn't notice it.
pub(crate) fn corners(t: &Theme) -> [Div; 4] {
    let round = px(t.radius.lg);
    let ground = t.colors.sidebar;
    // A ring as wide as the corner is round, seen through a window on that corner alone.
    let ring = |left: Pixels, top: Pixels| {
        div()
            .absolute()
            .left(left)
            .top(top)
            .size(round * 4.0)
            .border(round)
            .rounded(round * 2.0)
            .border_color(ground)
    };
    let corner = |ring: Div| div().absolute().size(round).overflow_hidden().child(ring);
    let (near, far) = (-round, -round * 2.0);
    [
        corner(ring(near, near)).top_0().left_0(),
        corner(ring(far, near)).top_0().right_0(),
        corner(ring(near, far)).bottom_0().left_0(),
        corner(ring(far, far)).bottom_0().right_0(),
    ]
}

/// How deep the soft edge under a header is.
const SOFT: f32 = 14.0;

/// Whether rows of `list` are out of sight over its top edge.
fn goes_on_above(top: ListOffset) -> bool {
    top.item_ix > 0 || top.offset_in_item > px(1.0)
}

/// A soft edge at the top of `list`, under a header without a line: what's scrolled away
/// fades out there instead of being cut. Nothing while the list is at its start.
pub(crate) fn soft_top(list: &ListState, t: &Theme) -> impl IntoElement + use<> {
    let (list, ground) = (list.clone(), t.colors.bg);
    let paint = move |at: Bounds<Pixels>, window: &mut gpui::Window| {
        if goes_on_above(list.logical_scroll_top()) {
            let (from, to) = (linear_color_stop(ground, 0.0), ground.opacity(0.0));
            let soft = linear_gradient(180.0, from, linear_color_stop(to, 1.0));
            // Not over the scrollbar.
            let wide = at.size.width - px(crate::ui::scrollbar::LANE);
            let edge = Bounds::new(point(at.left(), at.top()), size(wide, px(SOFT)));
            window.paint_quad(fill(edge, soft));
        }
    };
    canvas(|_, _, _| {}, move |at, _, window, _| paint(at, window))
        .absolute()
        .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_can_be_seen_on_the_ground_which_is_one_colour() {
        for dark in [false, true] {
            let c = Theme::load(dark).colors;
            assert_ne!(c.sidebar, c.bg);
            assert_eq!(c.sidebar, c.rail);
        }
    }
}
