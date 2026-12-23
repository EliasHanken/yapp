//! Pages inside a Settings page: a role, a new role, one of your apps. The header then says
//! where you are ("‹ Roles › Moderator"), and its first half is the way back. The back key
//! ([`back_key`]), a mouse's back button and the page's own tab go back too.
//!
//! The page keeps what's open in it, and where the keys go when that changes. This is what
//! goes around it: the header, and a place to scroll of its own, so the page is as you left
//! it when you come back.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, MouseButton, NavigationDirection, Role,
    SharedString, Stateful, Window, actions, div, prelude::*, px,
};

use super::{KEY_CONTEXT, SettingsEvent, SettingsPanel, SettingsTab, find::Findable as _};
use crate::back_key;
use crate::form;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::tooltip::Tooltip;

actions!(settings, [GoBack]);

pub(super) fn bind_keys(cx: &mut App) {
    back_key::bind(GoBack, KEY_CONTEXT, cx);
}

impl SettingsPanel {
    /// The name of the page open inside this one, if any.
    pub(super) fn inner_page(&self, cx: &App) -> Option<SharedString> {
        match self.tab {
            SettingsTab::Roles => self.roles.as_ref()?.read(cx).inner_page(),
            SettingsTab::Developer => self.developer.as_ref()?.read(cx).inner_page(),
            _ => None,
        }
    }

    /// Back to the page the open one is inside, if it's inside one.
    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.inner_page(cx).is_none() {
            return;
        }
        match (self.tab, &self.roles, &self.developer) {
            (SettingsTab::Roles, Some(page), _) => page.update(cx, |p, cx| p.go_back(cx)),
            (SettingsTab::Developer, _, Some(page)) => page.update(cx, |p, cx| p.go_back(cx)),
            _ => {}
        }
        cx.notify();
    }

    /// `settings`, going back on its keys and on a mouse's back button.
    pub(super) fn goes_back(
        &self,
        settings: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        settings
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go_back(cx)))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.go_back(cx)),
            )
    }

    /// The way back goes with the page it led out of: if it had the keys, Settings has them
    /// now, so Escape and Tab still work.
    pub(super) fn keep_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.back.is_focused(window) && self.inner_page(cx).is_none() {
            window.focus(&self.focus, cx);
        }
    }

    /// The top of the page: its name and what it's for, or where you are inside it.
    pub(super) fn page_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let label = self.tab.label();
        let close = icon_button("settings-close", Icon::Close, "Close (Esc)", &t)
            .focusable()
            .debug_selector(|| "settings-close".into())
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Dismiss)));
        let Some(name) = self.inner_page(cx) else {
            let says = Some(self.tab.description().into());
            return form::dialog_header(label, says, close, &t)
                .findable(label)
                .into_any_element();
        };
        div()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.title))
            .child(
                back_button(label, &back_key::here(cx), &self.back, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .child(icon(Icon::Disclose, 14.0, t.colors.muted).flex_none())
            .child(
                div()
                    .id("settings-here")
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
}

/// "‹ Roles": back to the page called `to`, as `key` does. Its arrow lines up with the page's left edge.
fn back_button(to: &'static str, key: &str, keys: &FocusHandle, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id("settings-back")
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Back to {to}")))
        .map(reachable)
        .track_focus(keys)
        .debug_selector(|| "settings-back".into())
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

#[cfg(test)]
mod tests {
    use gpui::{Entity, Pixels, Point, TestAppContext, VisualTestContext, point};
    use yapp_domain::{Role as WorkspaceRole, WorkspaceId};
    use yapp_protocol::roles::RoleDto;

    use super::super::find::{self, Found};
    use super::super::tests::panel_in;
    use super::*;
    use crate::a11y_tree;
    use crate::role_look::tests::{a_role, built_ins};

    type Panel<'a> = (
        Entity<SettingsPanel>,
        &'a mut VisualTestContext,
        tokio::runtime::Runtime,
    );

    /// The Roles page of a workspace you own, with the role called `name` first and enough
    /// others to scroll through.
    fn roles<'a>(cx: &'a mut TestAppContext, name: &str) -> Panel<'a> {
        let here = Some((WorkspaceId::new(), "Friends".to_owned()));
        let (view, cx, rt, _client) =
            panel_in(cx, SettingsTab::Roles, here, Some(WorkspaceRole::Owner));
        let others = (0..20).map(|i| a_role(&format!("Team {i}"), &[]));
        let all = [a_role(name, &[])].into_iter().chain(others);
        arrive(&view, cx, all.chain(built_ins()).collect());
        cx.update(|window, cx| {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        (view, cx, rt)
    }

    fn arrive(view: &Entity<SettingsPanel>, cx: &mut VisualTestContext, all: Vec<RoleDto>) {
        view.update(cx, |p, cx| {
            let page = p.roles.clone().expect("the Roles page");
            page.update(cx, |p, cx| p.pretend_loaded(all, cx));
        });
        cx.run_until_parked();
    }

    fn open_the_first(view: &Entity<SettingsPanel>, cx: &mut VisualTestContext) {
        view.update(cx, |p, cx| {
            let page = p.roles.clone().unwrap();
            page.update(cx, |p, cx| p.pretend_open_first(cx));
        });
        cx.run_until_parked();
        assert!(inside(view, cx).is_some(), "a role is open");
    }

    fn inside(view: &Entity<SettingsPanel>, cx: &mut VisualTestContext) -> Option<SharedString> {
        cx.update(|_, cx| view.read(cx).inner_page(cx))
    }

    /// What has the keys, as a screen reader names it.
    fn has_keys(cx: &mut VisualTestContext) -> Option<String> {
        let tree = a11y_tree::tree(cx);
        let key = tree.focus?;
        tree.nodes.into_iter().find(|n| n.key == key)?.label
    }

    #[gpui::test]
    fn the_header_says_where_you_are_and_leads_back(cx: &mut TestAppContext) {
        let (view, cx, _rt) = roles(cx, "Host");
        assert!(cx.debug_bounds("settings-back").is_none(), "on the list");
        open_the_first(&view, cx);
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Button", "Back to Roles") && tree.has("Heading", "Host"));
        let buttons = tree.with_role("Button");
        assert!(buttons.iter().all(|b| b.label.is_some()), "{buttons:?}");

        let at = cx.debug_bounds("settings-back").expect("the way back");
        cx.simulate_click(at.center(), Default::default());
        cx.run_until_parked();
        assert_eq!(inside(&view, cx), None);
        assert!(!a11y_tree::tree(cx).has("Button", "Back to Roles"));
        // On the role you came from, so ↓ goes on to the next.
        assert_eq!(has_keys(cx).as_deref(), Some("Host, 0 people"));
    }

    #[gpui::test]
    fn the_keys_the_mouse_and_the_tab_go_back_too(cx: &mut TestAppContext) {
        let (view, cx, _rt) = roles(cx, "Host");
        // As on a Norwegian Mac, which this may not be.
        cx.update(|_, cx| back_key::bind_to("cmd-ø", &GoBack, KEY_CONTEXT, cx));
        let here = cx.update(|_, cx| back_key::here(cx));
        for keys in ["cmd-[", "ctrl-[", "cmd-ø", &here] {
            open_the_first(&view, cx);
            cx.simulate_keystrokes(keys);
            assert_eq!(inside(&view, cx), None, "{keys}");
            // Nothing to go back to: nothing happens.
            cx.simulate_keystrokes(keys);
        }

        open_the_first(&view, cx);
        let at = cx.debug_bounds("settings-close").unwrap().center();
        let button = MouseButton::Navigate(NavigationDirection::Back);
        cx.simulate_mouse_down(at, button, Default::default());
        assert_eq!(inside(&view, cx), None, "the mouse");

        open_the_first(&view, cx);
        view.update(cx, |p, cx| p.go_to(SettingsTab::Roles, cx));
        assert_eq!(inside(&view, cx), None, "its own tab");
    }

    /// While you type, too: Alt+← goes back where it's the back key, and is left alone on
    /// macOS, where it moves by a word.
    #[gpui::test]
    fn alt_left_goes_back_from_a_text_box_but_not_on_macos(cx: &mut TestAppContext) {
        let (view, cx, _rt) = roles(cx, "Host");
        open_the_first(&view, cx);
        cx.update(|window, cx| {
            let page = view.read(cx).roles.clone().unwrap();
            let name = page.read(cx).name_field(cx);
            window.focus(&name, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("alt-left");
        let stays = cfg!(target_os = "macos");
        assert_eq!(inside(&view, cx).is_some(), stays);

        // As on Windows and Linux, wherever this runs.
        let alt_left = gpui::KeyBinding::new("alt-left", GoBack, Some(KEY_CONTEXT));
        cx.update(|_, cx| cx.bind_keys([alt_left]));
        cx.simulate_keystrokes("alt-left");
        assert_eq!(inside(&view, cx), None);
    }

    #[gpui::test]
    fn the_list_is_where_you_left_it_and_the_way_back_stays_in_view(cx: &mut TestAppContext) {
        let (view, cx, _rt) = roles(cx, "Host");
        let scrolls = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let p = view.read(cx);
                (p.page_scroll.clone(), p.inner_scroll.clone())
            })
        };
        let down: Point<Pixels> = point(px(0.0), px(-120.0));
        let (list, role) = scrolls(cx);
        open_the_first(&view, cx);
        let top = cx.debug_bounds("role-card-Voice rooms").expect("a card");
        view.update(cx, |p, cx| p.go_back(cx));
        cx.run_until_parked();
        list.set_offset(down);
        role.set_offset(down);
        open_the_first(&view, cx);
        let card = cx.debug_bounds("role-card-Voice rooms");
        assert_eq!(card, Some(top), "a role starts at its top");

        let before = cx.debug_bounds("settings-back").unwrap();
        role.set_offset(down);
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(role.offset(), down, "it's long enough to scroll");
        assert_eq!(cx.debug_bounds("settings-back"), Some(before));

        view.update(cx, |p, cx| p.go_back(cx));
        cx.run_until_parked();
        assert_eq!(list.offset(), down);
    }

    #[gpui::test]
    fn a_page_that_was_searched_for_shows_itself_not_what_was_open_in_it(cx: &mut TestAppContext) {
        let (view, cx, _rt) = roles(cx, "Host");
        open_the_first(&view, cx);
        view.update(cx, |p, cx| p.select_tab(SettingsTab::Sounds, cx));
        view.update(cx, |p, cx| {
            let (tab, name) = (SettingsTab::Roles, "Roles");
            p.show_found(Found { tab, name }, cx);
        });
        cx.run_until_parked();
        assert_eq!(inside(&view, cx), None);
        assert!(cx.update(|_, cx| find::marked("Roles", cx)));
    }

    #[gpui::test]
    fn a_long_name_leaves_room_for_close(cx: &mut TestAppContext) {
        let (view, cx, _rt) = roles(cx, "Host");
        let close = cx.debug_bounds("settings-close").unwrap();
        arrive(&view, cx, vec![a_role(&"W".repeat(80), &[])]);
        open_the_first(&view, cx);
        assert_eq!(cx.debug_bounds("settings-close"), Some(close));
    }

    #[gpui::test]
    fn the_keys_arent_lost_with_the_way_back(cx: &mut TestAppContext) {
        let (view, cx, _rt) = roles(cx, "Host");
        open_the_first(&view, cx);
        let (back, settings) = cx.update(|_, cx| {
            let p = view.read(cx);
            (p.back.clone(), p.focus.clone())
        });
        cx.update(|window, cx| window.focus(&back, cx));
        cx.run_until_parked();
        assert_eq!(has_keys(cx).as_deref(), Some("Back to Roles"));
        // Someone else deletes the role.
        arrive(&view, cx, built_ins());
        assert_eq!(inside(&view, cx), None);
        assert!(cx.update(|window, _| settings.is_focused(window)));
    }
}
