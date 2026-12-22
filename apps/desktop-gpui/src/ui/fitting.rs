//! A row that says less where there's less room, by its own width rather than the
//! window's: the same row stands in a wide channel, a thread and beside something large.

use gpui::{
    AnyElement, App, AvailableSpace, ContainerQuery, IntoElement as _, Styled as _, Window,
    container_query, div, px, size,
};

/// A row this high, as wide as what it's in: drawn as the first of `forms` that fits
/// there, or as the last. A form's row must fill its width (`.w_full()`) and hold back
/// nothing that can't shrink; what can shrink counts at the width it's given.
pub(crate) fn fitting<F: Copy + 'static>(
    forms: &'static [F],
    height: f32,
    draw: impl Fn(F, &mut Window, &mut App) -> AnyElement + 'static,
) -> ContainerQuery {
    container_query(move |room, window, cx| {
        let any_width = size(
            AvailableSpace::MaxContent,
            AvailableSpace::Definite(room.height),
        );
        let mut row = div().into_any_element();
        for form in forms {
            row = draw(*form, window, cx);
            if row.layout_as_root(any_width, window, cx).width <= room.width {
                break;
            }
        }
        row
    })
    .flex_none()
    .h(px(height))
}
