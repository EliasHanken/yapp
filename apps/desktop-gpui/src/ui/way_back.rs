//! Where you are inside a page, and the way back: "‹ Roles › Moderator". The first part goes
//! back; what you're in comes after [`inside`]. The keys that do the same are
//! [`crate::keys::BACK`] and its like: they ask for [`GoBack`], and what's around the keys goes
//! back.

use gpui::{
    Div, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Svg, actions, div, px,
};

use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::tooltip::Tooltip;

actions!(yapp, [GoBack]);

/// "‹ Roles": back to the page called `to`, as `key` does if one goes there. Its arrow lines
/// up with the page's left edge.
pub(crate) fn back_to(
    id: impl Into<SharedString>,
    to: impl Into<SharedString>,
    key: Option<String>,
    t: &Theme,
) -> Stateful<Div> {
    let (id, to, c) = (id.into(), to.into(), t.colors);
    reachable(div().id(id.clone()))
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Back to {to}")))
        .debug_selector(move || id.to_string())
        .tooltip(Tooltip::with_keys("Back", key.as_deref(), *t))
        .flex_none()
        .h(px(t.layout.icon_button))
        .ml(px(-form::ICON_INSET))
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
        .child(icon(Icon::Previous, t.layout.icon, c.soft).flex_none())
        .child(div().min_w_0().truncate().child(to))
}

/// Between the way back and the name of what you're in.
pub(crate) fn inside(t: &Theme) -> Svg {
    icon(Icon::Disclose, 14.0, t.colors.muted).flex_none()
}
