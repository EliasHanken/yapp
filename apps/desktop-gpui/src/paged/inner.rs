//! Pages inside a page: a role, a new role, one of your apps. The header then says where you
//! are ("[‹] Roles / Moderator"), and before that is the way back. The back key
//! ([`keys::BACK_IN_PAGES`]), a mouse's back button and the page's own entry in the list go back too.
//!
//! The view keeps what's open in its page, and where the keys go when that changes. This is
//! what goes around it: the header, and a place to scroll of its own, so the page is as you
//! left it when you come back.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, MouseButton, NavigationDirection, Role,
    ScrollHandle, SharedString, Stateful, Window, div, prelude::*, px,
};

use super::{Paged, Tab as _, find::Findable as _};
use crate::icons::Icon;
use crate::keys;
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;
use crate::ui::way_back::{self, GoBack, back_button, out_of};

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

/// How far the button that closes the window is from its corner.
const CLOSE_AT: f32 = 14.0;

/// Closes the window, from its top right corner.
pub(super) fn close<V: Paged>(view: &V, cx: &mut Context<V>) -> Stateful<Div> {
    let id = SharedString::from(format!("{}-close", V::NAME));
    icon_button(id.clone(), Icon::Close, "Close (Esc)", &view.theme())
        .focusable()
        .debug_selector(move || id.to_string())
        .absolute()
        .top(px(CLOSE_AT))
        .right(px(CLOSE_AT))
        .on_click(cx.listener(|_, _, _, cx| V::dismiss(cx)))
}

/// The top of the page: its name and what it's for, or where you are inside it.
pub(super) fn header<V: Paged>(view: &V, cx: &mut Context<V>) -> AnyElement {
    let t = view.theme();
    let frame = view.frame();
    let label = frame.tab.label();
    let id = |what: &str| SharedString::from(format!("{}-{what}", V::NAME));
    // Beside the button that closes it, which a narrow page reaches.
    let header = div().pr(px(t.layout.icon_button));
    let Some(name) = view.inner_page(cx) else {
        let says = frame.tab.description();
        return header
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id(id("title"))
                    .role(Role::Heading)
                    .aria_label(label)
                    .text_size(px(t.size.title + 5.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
                    .findable(label),
            )
            .child(
                div()
                    .id(id("title-says"))
                    .role(Role::Note)
                    .aria_label(says)
                    .text_size(px(t.size.body))
                    .text_color(t.colors.muted)
                    .child(says),
            )
            .into_any_element();
    };
    let key = keys::BACK_IN_PAGES.here(cx);
    let around = view.around_inner_page(cx);
    let around = around.unwrap_or_else(|| label.into());
    header
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .text_size(px(t.size.title))
        .child(out_of(
            back_button(id("back"), &around, Some(key), &t).track_focus(&frame.inner.back),
            around,
            cx.listener(|this: &mut V, _, _, cx| this.go_back(cx)),
            &t,
        ))
        .child(way_back::inside(&t))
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
        .into_any_element()
}
