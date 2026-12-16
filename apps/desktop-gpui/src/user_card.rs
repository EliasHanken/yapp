//! The user card at the bottom of the sidebar (M1 slice 7b): your avatar with your status,
//! your name, the settings gear, and a menu to choose your status.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, MouseDownEvent, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Toggled, Window, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ConnectionState;
use yapp_domain::{Presence, Status};

use crate::icons::{Icon, icon, icon_button};
use crate::popover;
use crate::shell::Shell;
use crate::status;
use crate::theme::Theme;

const AVATAR: f32 = 36.0;
/// The status menu's width: wider than the sidebar can be, so its hints stay on one line.
const MENU_WIDTH: f32 = 264.0;

impl Shell {
    pub(crate) fn render_user_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user();
        let connected = self.connection == ConnectionState::Online;
        let mine = self.client.my_presence();
        // Your own face lights while you talk, as it does for others in voice.
        let picture = crate::voice::speaking_ring(
            self.render_avatar(&me, AVATAR, cx).into_any_element(),
            AVATAR,
            self.speaking_level(me.id),
            &t,
        );
        let shown = if self.fixture {
            Status::Offline
        } else {
            self.client.my_status()
        };
        let avatar = status::with_status(picture, AVATAR, shown, c.surface_side, &t);
        // Under the name: a connection problem if there is one, else your status unless
        // it's plain online (the dot says that), else your username.
        let (caption, caption_color) = match (&self.connection, self.fixture) {
            (_, true) => ("Offline fixture".to_string(), c.ink_muted),
            (ConnectionState::Online, _) if shown == Status::Idle && mine == Presence::Online => {
                ("Idle".to_string(), c.ink_muted)
            }
            (ConnectionState::Online, _) if mine == Presence::Online => {
                (format!("@{}", me.username), c.ink_muted)
            }
            (ConnectionState::Online, _) => (status::choice_label(mine).to_owned(), c.ink_muted),
            (ConnectionState::Connecting, _) => ("Connecting…".to_string(), c.ink_muted),
            (ConnectionState::Offline { retry_in_ms }, _) => (
                format!("Offline · retrying in {} s", retry_in_ms.div_ceil(1000)),
                c.warning,
            ),
            (ConnectionState::AuthExpired, _) => ("Session expired".to_string(), c.danger),
        };
        let aria = format!(
            "{}, {}. Choose a status",
            me.display_name,
            status::label(shown)
        );
        div()
            .relative()
            .border_t_1()
            .border_color(c.line)
            .px(Theme::space(2))
            .py(Theme::space(2))
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .child(
                div()
                    .id("user-card")
                    .role(Role::Button)
                    .aria_label(SharedString::from(aria))
                    .tab_stop(true)
                    .flex_1()
                    .min_w_0()
                    .px(Theme::space(2))
                    .py(px(4.0))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .when(self.status_menu.is_open(), |d| d.bg(c.surface_hover))
                    .when(!self.fixture, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c.surface_hover))
                            .focus_visible(|s| s.border_color(c.focus_ring))
                            .on_click(cx.listener(|this, click, _, cx| {
                                this.status_menu.clicked(popover::pressed_at(click));
                                this.presence_error = None;
                                cx.notify();
                            }))
                    })
                    .child(avatar)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(t.size.small))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(me.display_name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(t.size.caption))
                                    .text_color(caption_color)
                                    .child(caption),
                            ),
                    ),
            )
            .when(!self.fixture, |d| {
                d.child(
                    icon_button("open-settings", Icon::Settings, "Settings", &t).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.status_menu.close();
                            this.toggle_settings(window, cx)
                        }),
                    ),
                )
            })
            // The menu floats above the window from the card's top-left corner, so the
            // sidebar's width and edge don't box it in; it stays inside the window.
            .when(self.status_menu.is_open(), |d| {
                d.child(
                    div().absolute().top_0().left(Theme::space(2)).child(
                        deferred(
                            anchored()
                                .anchor(Anchor::BottomLeft)
                                .offset(point(px(0.0), px(-6.0)))
                                .snap_to_window_with_margin(px(8.0))
                                .child(self.render_status_menu(connected, cx)),
                        )
                        .with_priority(1),
                    ),
                )
            })
            .into_any_element()
    }

    /// Above the card: the four statuses, the one you chose ticked, and Edit profile.
    fn render_status_menu(&self, connected: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let note = match (&self.presence_error, connected) {
            (Some(e), _) => Some((e.clone(), self.theme.colors.danger)),
            (None, false) => Some((
                "Connect to change your status.".to_owned(),
                self.theme.colors.ink_muted,
            )),
            (None, true) => None,
        };
        status_menu(
            self.client.my_presence(),
            connected,
            note,
            &self.theme,
            cx.listener(|this, p: &Presence, _, cx| this.choose_presence(*p, cx)),
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.status_menu.close();
                this.toggle_settings(window, cx)
            }),
        )
        .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, _, cx| {
            this.status_menu.pressed_outside(press.position);
            cx.notify();
        }))
    }

    fn choose_presence(&mut self, presence: Presence, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_presence(presence).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => {
                        s.status_menu.close();
                        s.presence_error = None;
                    }
                    Ok(Err(e)) => s.presence_error = Some(format!("Couldn't change it: {e}")),
                    Err(e) => s.presence_error = Some(format!("Couldn't change it: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The status menu: the four statuses, `mine` ticked, then `note` (a problem or a hint)
/// and Edit profile. While not `connected` the statuses can't be chosen.
fn status_menu(
    mine: Presence,
    connected: bool,
    note: Option<(String, Hsla)>,
    t: &Theme,
    choose: impl Fn(&Presence, &mut Window, &mut App) + 'static,
    edit_profile: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let c = t.colors;
    let choose = Rc::new(choose);
    div()
        .id("status-menu")
        .role(Role::Menu)
        .aria_label("Status")
        .w(px(MENU_WIDTH))
        .p(Theme::space(1))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.surface_base)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .children(Presence::ALL.into_iter().enumerate().map(|(i, p)| {
            let chosen = p == mine;
            let shown = match p {
                Presence::Invisible => Status::Offline,
                p => p.shown(true),
            };
            div()
                .id(("status-choice", i))
                .role(Role::MenuItemRadio)
                .aria_label(status::choice_label(p))
                .aria_toggled(if chosen {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .tab_stop(connected)
                .px(Theme::space(2))
                .py(px(6.0))
                .rounded(px(t.radius.sm))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .when(!connected, |d| {
                    // GPUI has no disabled state for an element; AccessKit's lets screen
                    // readers say the status can't be chosen yet rather than skip it.
                    d.opacity(0.5)
                        .a11y_synthetic_children(|b| b.parent_node().set_disabled())
                })
                .when(connected, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(c.surface_hover))
                        .focus_visible(|s| s.bg(c.surface_hover))
                        .on_click({
                            let choose = choose.clone();
                            move |_, window, cx| choose(&p, window, cx)
                        })
                })
                .child(
                    div()
                        .w(px(16.0))
                        .flex()
                        .justify_center()
                        .child(status::badge(shown, 10.0, c.surface_base, t)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(t.size.small))
                                .font_weight(FontWeight::MEDIUM)
                                .child(status::choice_label(p)),
                        )
                        .child(
                            div()
                                .text_size(px(t.size.caption))
                                .text_color(c.ink_muted)
                                .child(status::choice_hint(p)),
                        ),
                )
                .when(chosen, |d| d.child(icon(Icon::Check, 14.0, c.accent)))
        }))
        .when_some(note, |d, (text, color)| {
            d.child(
                div()
                    .px(Theme::space(2))
                    .py(px(4.0))
                    .text_size(px(t.size.caption))
                    .text_color(color)
                    .child(text),
            )
        })
        .child(div().my(px(3.0)).h(px(1.0)).bg(c.line))
        .child(
            div()
                .id("status-edit-profile")
                .role(Role::MenuItem)
                .aria_label("Edit profile")
                .tab_stop(true)
                .px(Theme::space(2))
                .py(px(6.0))
                .rounded(px(t.radius.sm))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .text_size(px(t.size.small))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.bg(c.surface_hover))
                .on_click(edit_profile)
                .child(div().w(px(16.0)).flex().justify_center().child(icon(
                    Icon::Edit,
                    14.0,
                    c.ink_muted,
                )))
                .child("Edit profile"),
        )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, Render, TestAppContext};

    use super::*;

    struct Menu {
        connected: bool,
        chosen: Rc<Cell<Option<Presence>>>,
    }

    impl Render for Menu {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let chosen = self.chosen.clone();
            div().size_full().child(status_menu(
                Presence::Online,
                self.connected,
                None,
                &Theme::load(true),
                move |p, _, _| chosen.set(Some(*p)),
                |_, _, _| {},
            ))
        }
    }

    fn menu(cx: &mut TestAppContext, connected: bool) -> crate::a11y_tree::A11yTree {
        let (_, cx) = cx.add_window_view(|_, _| Menu {
            connected,
            chosen: Rc::default(),
        });
        crate::a11y_tree::tree(cx)
    }

    #[gpui::test]
    fn every_status_menu_item_is_named_and_pressable(cx: &mut TestAppContext) {
        let tree = menu(cx, true);
        let items: Vec<_> = tree
            .with_role("MenuItemRadio")
            .into_iter()
            .chain(tree.with_role("MenuItem"))
            .collect();
        let names: Vec<_> = items.iter().map(|i| i.label.as_deref()).collect();
        assert_eq!(
            names,
            [
                Some("Online"),
                Some("Idle"),
                Some("Do not disturb"),
                Some("Invisible"),
                Some("Edit profile"),
            ]
        );
        for item in items {
            assert!(item.accepts("Click"), "{item:?}");
        }
    }

    #[gpui::test]
    fn the_chosen_status_is_checked(cx: &mut TestAppContext) {
        let tree = menu(cx, true);
        assert_eq!(tree.labelled("Online").toggled.as_deref(), Some("True"));
        assert_eq!(tree.labelled("Idle").toggled.as_deref(), Some("False"));
    }
}
