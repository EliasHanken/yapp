//! "‹ Roles": the way back from a page inside another, in the header of the inner one.

use gpui::{Div, FocusHandle, Role, SharedString, Stateful, prelude::*, px};

use super::focus::reachable;
use super::tooltip::Tooltip;
use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;

/// Back to the page called `to`, as `key` does. `id` names it for tests too.
pub(crate) fn back_button(
    id: &'static str,
    to: &'static str,
    key: &str,
    keys: &FocusHandle,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    gpui::div()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Back to {to}")))
        .map(reachable)
        .track_focus(keys)
        .debug_selector(move || id.into())
        .tooltip(Tooltip::with_keys("Back", Some(key), *t))
        .flex_none()
        .h(px(t.layout.icon_button))
        .px(px(form::ICON_INSET - 1.0))
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_color(c.soft)
        .hover(|s| s.bg(c.hover).text_color(c.text))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .cursor_pointer()
        .child(icon(Icon::Previous, t.layout.icon, c.soft))
        .child(to)
}
