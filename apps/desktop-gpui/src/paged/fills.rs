//! Such a window in the place of the sidebar and the page, instead of lying over them: its list
//! is the sidebar, with the way back on top and your call at the foot, and the page beside it
//! has a line that says where you are. The rail stays beside both. It leads back to where you
//! were on its first button, on Escape, on [`keys::BACK_IN_PAGES`] and on a mouse's back button.
//!
//! What it says of the rest of the window, [`Fills`], the shell tells the view.

use gpui::{
    AnyView, Context, Div, FontWeight, Role, SharedString, Window, div, prelude::*, px, relative,
};

use super::{LIST_WIDTH, Paged, Tab as _, find::Findable as _};
use crate::form;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::sidebar::BESIDE_FROM;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::keycap::keycap;
use crate::ui::tooltip::Tooltip;

/// The page's text is no wider than this, in the middle of the room there is.
const COLUMN: f32 = 640.0;

/// One that has the place of the sidebar and the page.
#[derive(Clone, Default)]
pub(crate) struct Fills {
    /// Where it leads back to: "#general", "Activity". Empty if there's no place to name.
    pub back_to: SharedString,
    /// Your call, at the foot of the list.
    pub call: Option<AnyView>,
}

/// Whether the list has the sidebar's width: in a window with room for that beside a page.
pub(super) fn roomy(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= BESIDE_FROM
}

/// How wide the list is.
pub(super) fn list_width(t: &Theme, window: &Window) -> f32 {
    match roomy(window) {
        true => t.layout.sidebar_width,
        false => LIST_WIDTH,
    }
}

/// `content` in the middle of the page.
pub(super) fn in_the_middle(content: impl IntoElement) -> Div {
    div().flex_none().flex().justify_center().child(
        div()
            .w(relative(1.0))
            .max_w(px(COLUMN))
            .flex()
            .flex_col()
            .child(content),
    )
}

/// The top of the list: back to where you were.
pub(super) fn way_back<V: Paged>(
    view: &V,
    fills: &Fills,
    window: &Window,
    cx: &mut Context<V>,
) -> Div {
    let t = view.theme();
    let c = t.colors;
    let roomy = roomy(window);
    let to = fills.back_to.clone();
    let said = match to.is_empty() {
        true => SharedString::from("Back"),
        false => format!("Back to {to}").into(),
    };
    let id = SharedString::from(format!("{}-leave", V::NAME));
    // In a narrow list the arrow says it, and the place has the room.
    let words = match (to.is_empty(), roomy) {
        (true, _) => Some("Back"),
        (false, true) => Some("Back to"),
        (false, false) => None,
    };
    let button = reachable(div().id(id.clone()))
        .role(Role::Button)
        .aria_label(said.clone())
        .debug_selector(move || id.to_string())
        .tooltip(Tooltip::with_keys(
            said,
            keys::BACK_IN_PAGES.keys.first().copied(),
            t,
        ))
        .flex_1()
        .min_w_0()
        .h(px(t.layout.icon_button))
        .px(px(form::ICON_INSET - 1.0))
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(t.size.body))
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .on_click(cx.listener(|_, _, _, cx| V::dismiss(cx)))
        .child(icon(Icon::Previous, t.layout.icon, c.soft).flex_none())
        .children(words.map(|words| div().flex_none().text_color(c.soft).child(words)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(to),
        );
    div()
        .flex_none()
        .h(px(t.layout.header_height))
        .px(Theme::space(2))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .border_b_1()
        .border_color(c.line)
        .child(button)
        .children(roomy.then(|| keycap(keys::CLOSE.shown(), &t)))
}

/// The line over the page: "Settings / Voice".
pub(super) fn where_you_are<V: Paged>(view: &V, name: SharedString) -> Div {
    let t = view.theme();
    let c = t.colors;
    div()
        .debug_selector(|| format!("{}-where", V::NAME))
        .flex_none()
        .h(px(t.layout.header_height))
        .px(Theme::space(4))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .border_b_1()
        .border_color(c.line)
        .text_size(px(t.size.body))
        .text_color(c.soft)
        .child(div().flex_none().child(name))
        .child(div().flex_none().text_color(c.muted).child("/"))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(c.text)
                .font_weight(FontWeight::SEMIBOLD)
                .child(view.frame().tab.label()),
        )
}

/// The page's name and what it's for, on top of what's on it.
pub(super) fn title<V: Paged>(view: &V) -> Div {
    let t = view.theme();
    let tab = view.frame().tab;
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .pb(Theme::space(5))
        .child(
            div()
                .id(SharedString::from(format!("{}-title", V::NAME)))
                .role(Role::Heading)
                .aria_label(tab.label())
                .text_size(px(t.size.title + 5.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tab.label())
                .findable(tab.label()),
        )
        .child(
            div()
                .id(SharedString::from(format!("{}-title-says", V::NAME)))
                .role(Role::Note)
                .aria_label(tab.description())
                .text_size(px(t.size.body))
                .text_color(t.colors.muted)
                .child(tab.description()),
        )
}
