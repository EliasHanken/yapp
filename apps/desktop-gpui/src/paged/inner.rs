//! Pages inside a page: a role, a new role, one of your apps. The header then says where you
//! are ("‹ Roles › Moderator"), and its first half is the way back. The back key
//! ([`back_key`]), a mouse's back button and the page's own entry in the list go back too.
//!
//! The view keeps what's open in its page, and where the keys go when that changes. This is
//! what goes around it: the header, and a place to scroll of its own, so the page is as you
//! left it when you come back.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, MouseButton, NavigationDirection, Role,
    ScrollHandle, SharedString, Stateful, Window, actions, div, prelude::*, px,
};

use super::{KEY_CONTEXT, Paged, Tab as _, find::Findable as _};
use crate::back_key;
use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::tooltip::Tooltip;

actions!(paged, [GoBack]);

pub(super) fn bind_keys(cx: &mut App) {
    back_key::bind(GoBack, KEY_CONTEXT, cx);
}

/// What the window keeps for the page inside the one on screen.
pub(crate) struct Inner {
    /// How far it's scrolled.
    pub(crate) scroll: ScrollHandle,
    /// The way back from it.
    back: FocusHandle,
}

impl Inner {
    pub(super) fn new(cx: &App) -> Self {
        Inner {
            scroll: ScrollHandle::default(),
            back: cx.focus_handle().tab_stop(true),
        }
    }

    /// One opened: it starts at its top.
    pub(crate) fn opened(&self) {
        self.scroll.set_offset(Default::default());
    }
}

/// `window`, going back on its keys and on a mouse's back button.
pub(super) fn goes_back<V: Paged>(window: Stateful<Div>, cx: &mut Context<V>) -> Stateful<Div> {
    window
        .on_action(cx.listener(|this: &mut V, _: &GoBack, _, cx| this.go_back(cx)))
        .on_mouse_down(
            MouseButton::Navigate(NavigationDirection::Back),
            cx.listener(|this: &mut V, _, _, cx| this.go_back(cx)),
        )
}

/// The way back goes with the page it led out of: if it had the keys, the page has them now,
/// so Escape and Tab still work.
pub(super) fn keep_keys<V: Paged>(view: &V, window: &mut Window, cx: &mut Context<V>) {
    let frame = view.frame();
    if frame.inner.back.is_focused(window) && view.inner_page(cx).is_none() {
        window.focus(&frame.page, cx);
    }
}

/// The top of the page: its name and what it's for, or where you are inside it.
pub(super) fn header<V: Paged>(view: &V, cx: &mut Context<V>) -> AnyElement {
    let t = view.theme();
    let frame = view.frame();
    let label = frame.tab.label();
    let id = |what: &str| SharedString::from(format!("{}-{what}", V::NAME));
    let closes = id("close");
    let close = icon_button(closes.clone(), Icon::Close, "Close (Esc)", &t)
        .focusable()
        .debug_selector(move || closes.to_string())
        .on_click(cx.listener(|_, _, _, cx| V::dismiss(cx)));
    let Some(name) = view.inner_page(cx) else {
        let says = Some(frame.tab.description().into());
        return form::dialog_header(label, says, close, &t)
            .findable(label)
            .into_any_element();
    };
    let key = back_key::here(cx);
    div()
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .text_size(px(t.size.title))
        .child(
            back_button(id("back"), label, &key, &frame.inner.back, &t)
                .on_click(cx.listener(|this: &mut V, _, _, cx| this.go_back(cx))),
        )
        .child(icon(Icon::Disclose, 14.0, t.colors.muted).flex_none())
        .child(
            div()
                .id(id("here"))
                .role(Role::Heading)
                .aria_label(name.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(close.flex_none().mr(px(-form::ICON_INSET)))
        .into_any_element()
}

/// "‹ Roles": back to the page called `to`, as `key` does. Its arrow lines up with the page's left edge.
fn back_button(
    id: SharedString,
    to: &'static str,
    key: &str,
    keys: &FocusHandle,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id.clone())
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Back to {to}")))
        .map(reachable)
        .track_focus(keys)
        .debug_selector(move || id.to_string())
        .tooltip(Tooltip::with_keys("Back", Some(key), *t))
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
        .child(icon(Icon::Previous, t.layout.icon, c.soft))
        .child(to)
}
