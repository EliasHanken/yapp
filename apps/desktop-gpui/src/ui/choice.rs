//! One of a few small things to choose from: a colour, a shape, an icon.

use gpui::{
    Div, InteractiveElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// A choice called `name`, with a ring round the chosen one; `round` is the ring's corner.
/// The caller puts it in a radio group and gives it what's inside.
pub(crate) fn choice(
    id: String,
    name: String,
    chosen: bool,
    round: f32,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .role(Role::RadioButton)
        .aria_label(SharedString::from(name.clone()))
        .aria_toggled(chosen.into())
        .map(reachable)
        .tip(Tooltip::builder(name, *t))
        .flex_none()
        .p(px(2.0))
        .rounded(px(round))
        .border_2()
        .border_color(match chosen {
            true => c.text,
            false => gpui::transparent_black(),
        })
        .cursor_pointer()
        .focus_visible(|s| s.border_color(c.focus_ring))
}
