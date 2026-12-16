//! The profile bar at the bottom of the sidebar: your picture and your name (they open
//! your profile card), the status on your picture's corner (it opens the status menu),
//! and the Settings gear.

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, MouseDownEvent, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::ConnectionState;
use yapp_domain::{Presence, Status};

use crate::icons::Icon;
use crate::popover;
use crate::shell::Shell;
use crate::status;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{self, Menu, MenuEvent, MenuItem};

const AVATAR: AvatarSize = AvatarSize::Message;
/// The status menu's width: wider than the sidebar can be, so its hints stay on one line.
const MENU_WIDTH: f32 = 264.0;

/// What the status menu's items do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusAction {
    Choose(Presence),
    EditProfile,
}

impl Shell {
    pub(crate) fn render_user_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user();
        let connected = self.connection == ConnectionState::Online;
        let mine = self.client.my_presence();
        // Your own face lights while you talk, as it does for others in voice.
        let picture = crate::voice::speaking_ring(
            self.render_avatar(&me, AVATAR.px(), cx).into_any_element(),
            AVATAR.px(),
            self.speaking_level(me.id),
            &t,
        );
        let shown = if self.fixture {
            Status::Offline
        } else {
            self.client.my_status()
        };
        // Under the name: a connection problem if there is one, else your status unless
        // it's plain online (the dot says that), else your username.
        let (caption, caption_color) = match (&self.connection, self.fixture) {
            (_, true) => ("Offline fixture".to_string(), c.muted),
            (ConnectionState::Online, _) if shown == Status::Idle && mine == Presence::Online => {
                ("Idle".to_string(), c.muted)
            }
            (ConnectionState::Online, _) if mine == Presence::Online => {
                (format!("@{}", me.username), c.muted)
            }
            (ConnectionState::Online, _) => (status::choice_label(mine).to_owned(), c.muted),
            (ConnectionState::Connecting, _) => ("Connecting…".to_string(), c.muted),
            (ConnectionState::Offline { retry_in_ms }, _) => (
                format!("Offline · retrying in {} s", retry_in_ms.div_ceil(1000)),
                c.warning,
            ),
            (ConnectionState::AuthExpired, _) => ("Session expired".to_string(), c.danger),
        };
        let open = self.status_menu.is_open();
        let card_open = self.profile_card.is_open();
        let picture = picture_and_status(
            picture,
            shown,
            !self.fixture,
            open,
            &t,
            cx.listener(|this, click, window, cx| {
                this.toggle_profile_card(popover::pressed_at(click), window, cx)
            }),
            cx.listener(|this, click, window, cx| {
                this.profile_card.close();
                this.status_menu.clicked(popover::pressed_at(click));
                this.presence_error = None;
                if this.status_menu.is_open() {
                    this.status_menu_keys.opened(window, cx);
                }
                cx.notify();
            }),
        );
        let name = div()
            .id("profile-button")
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{}, {caption}. Your profile",
                me.display_name
            )))
            .aria_expanded(card_open)
            .tab_stop(!self.fixture)
            .flex_1()
            .min_w_0()
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .flex()
            .flex_col()
            .when(card_open, |d| d.bg(c.hover))
            .when(!self.fixture, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(c.hover))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .on_click(cx.listener(|this, click, window, cx| {
                        this.toggle_profile_card(popover::pressed_at(click), window, cx)
                    }))
            })
            .child(
                div()
                    .truncate()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::MEDIUM)
                    .child(me.display_name.clone()),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(t.size.caption))
                    .text_color(caption_color)
                    .child(caption),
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
            .child(picture)
            .child(name)
            .when(!self.fixture, |d| {
                d.child(
                    IconButton::new("open-settings", Icon::Settings, "Settings")
                        .shortcut("mod-,")
                        .build(&t)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.status_menu.close();
                            this.profile_card.close();
                            this.toggle_settings(window, cx)
                        })),
                )
            })
            // The menu floats above the window from the bar's top-left corner, so the
            // sidebar's width and edge don't box it in; it stays inside the window.
            .when(card_open, |d| {
                let card = self.render_profile_card(cx);
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(Theme::space(2))
                        .child(menu::floating(
                            card,
                            Anchor::BottomLeft,
                            point(px(0.0), px(-6.0)),
                            None,
                        )),
                )
            })
            .when(open, |d| {
                let menu = self.render_status_menu(connected, cx);
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(Theme::space(2))
                        .child(menu::floating(
                            menu,
                            Anchor::BottomLeft,
                            point(px(0.0), px(-6.0)),
                            None,
                        )),
                )
            })
            .into_any_element()
    }

    /// Above the bar: the four statuses, the one you chose ticked, and Edit profile.
    fn render_status_menu(&self, connected: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.theme.colors;
        let note = match (&self.presence_error, connected) {
            (Some(e), _) => Some((e.clone(), c.danger)),
            (None, false) => Some(("Connect to change your status.".to_owned(), c.muted)),
            (None, true) => None,
        };
        status_menu(self.client.my_presence(), connected, note, &self.theme)
            .build(
                &self.status_menu_keys,
                |this: &mut Self| &mut this.status_menu_keys,
                |this, event, window, cx| match event {
                    MenuEvent::Chose(StatusAction::Choose(p)) => {
                        this.choose_presence(p, window, cx)
                    }
                    MenuEvent::Chose(StatusAction::EditProfile) => {
                        this.close_status_menu(window, cx);
                        this.toggle_settings(window, cx)
                    }
                    MenuEvent::Dismissed => this.close_status_menu(window, cx),
                },
                &self.theme,
                cx,
            )
            .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, window, cx| {
                this.status_menu.pressed_outside(press.position);
                // Give the keys back to the composer, unless the press put them
                // somewhere else.
                cx.defer_in(window, |this, window, cx| {
                    if this.status_menu_keys.has_focus(window) {
                        this.focus_composer(window, cx);
                    }
                });
                cx.notify();
            }))
    }

    /// Close the status menu and give the keys back to the composer.
    fn close_status_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status_menu.close();
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Set your status; the menu closes once the server has it, and stays open with
    /// the reason if it didn't take.
    fn choose_presence(&mut self, presence: Presence, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_presence(presence).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                match result {
                    Ok(Ok(())) => {
                        s.presence_error = None;
                        if s.status_menu.is_open() {
                            s.close_status_menu(window, cx);
                        }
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

/// Your picture, which opens your profile card, with your status on its corner as a
/// button of its own, which opens the status menu (#145). The badge is drawn over the
/// picture and takes the press, so a click on it never reaches the picture too. Only
/// the badge is a tab stop: from the keyboard, your name opens the card. While not
/// `active` (the offline fixture) neither does anything.
fn picture_and_status(
    picture: AnyElement,
    shown: Status,
    active: bool,
    menu_open: bool,
    t: &Theme,
    on_picture: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_status: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let c = t.colors;
    let picture = div()
        .id("profile-picture")
        .role(Role::Button)
        .aria_label("Your profile")
        .size_full()
        .when(active, |d| d.cursor_pointer().on_click(on_picture))
        .child(picture);
    let badge = status::corner_badge(AVATAR.px(), shown, c.sidebar, t)
        .id("status-button")
        .role(Role::Button)
        .aria_label(SharedString::from(format!(
            "{}. Choose a status",
            status::label(shown)
        )))
        .aria_expanded(menu_open)
        .tab_stop(active)
        .occlude()
        .when(active, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.bg(c.focus_ring))
                .on_click(on_status)
        });
    div()
        .flex_none()
        .relative()
        .m(Theme::space(1))
        .size(px(AVATAR.px()))
        .child(picture)
        .child(badge)
}

/// The status menu: the four statuses, `mine` ticked, then `note` (a problem or a hint)
/// and Edit profile. While not `connected` the statuses can't be chosen.
fn status_menu(
    mine: Presence,
    connected: bool,
    note: Option<(String, Hsla)>,
    t: &Theme,
) -> Menu<StatusAction> {
    let ring = t.colors.panel;
    let menu = Presence::ALL
        .into_iter()
        .fold(Menu::new("status-menu", "Status"), |menu, p| {
            let shown = match p {
                Presence::Invisible => Status::Offline,
                p => p.shown(true),
            };
            menu.item(
                MenuItem::new(StatusAction::Choose(p), status::choice_label(p))
                    .lead(status::badge(shown, 10.0, ring, t))
                    .detail(status::choice_hint(p))
                    .checked(p == mine)
                    .enabled(connected),
            )
        })
        .width(MENU_WIDTH);
    let menu = match note {
        Some((text, color)) => menu.note(text, color),
        None => menu,
    };
    menu.separator()
        .item(MenuItem::new(StatusAction::EditProfile, "Edit profile").icon(Icon::Edit))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, Render, TestAppContext};

    use super::*;
    use crate::ui::menu::MenuState;

    struct StatusMenu {
        connected: bool,
        keys: MenuState,
        heard: Rc<RefCell<Vec<MenuEvent<StatusAction>>>>,
    }

    impl Render for StatusMenu {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let heard = self.heard.clone();
            div().size_full().child(
                status_menu(Presence::Online, self.connected, None, &t).build(
                    &self.keys,
                    |this: &mut Self| &mut this.keys,
                    move |_, event, _, _| heard.borrow_mut().push(event),
                    &t,
                    cx,
                ),
            )
        }
    }

    type Heard = Rc<RefCell<Vec<MenuEvent<StatusAction>>>>;

    fn menu(cx: &mut TestAppContext, connected: bool) -> (&mut gpui::VisualTestContext, Heard) {
        cx.update(menu::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| StatusMenu {
            connected,
            keys: MenuState::new(cx),
            heard: log,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    #[gpui::test]
    fn every_status_menu_item_is_named_and_pressable(cx: &mut TestAppContext) {
        let (cx, _) = menu(cx, true);
        let tree = crate::a11y_tree::tree(cx);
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
        let (cx, _) = menu(cx, true);
        let tree = crate::a11y_tree::tree(cx);
        assert_eq!(tree.labelled("Online").toggled.as_deref(), Some("True"));
        assert_eq!(tree.labelled("Idle").toggled.as_deref(), Some("False"));
    }

    #[gpui::test]
    fn the_keys_move_through_the_menu_and_choose(cx: &mut TestAppContext) {
        let (cx, heard) = menu(cx, true);
        cx.simulate_keystrokes("down down enter");
        assert_eq!(
            *heard.borrow(),
            [MenuEvent::Chose(StatusAction::Choose(Presence::Idle))]
        );
        cx.simulate_keystrokes("up up enter");
        assert_eq!(
            heard.borrow().last(),
            Some(&MenuEvent::Chose(StatusAction::EditProfile)),
            "up from the first wraps round to the last"
        );
        cx.simulate_keystrokes("escape");
        assert_eq!(heard.borrow().last(), Some(&MenuEvent::Dismissed));
    }

    struct Picture {
        heard: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Picture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let (profile, status) = (self.heard.clone(), self.heard.clone());
            // The picture's top-left corner sits at (PAD, PAD) less the slot's margin.
            div().size_full().p(px(PAD)).child(picture_and_status(
                div().size_full().bg(t.colors.accent).into_any_element(),
                Status::Online,
                true,
                false,
                &t,
                move |_, _, _| profile.borrow_mut().push("profile"),
                move |_, _, _| status.borrow_mut().push("status"),
            ))
        }
    }

    const PAD: f32 = 20.0;

    #[gpui::test]
    fn the_status_dot_opens_the_status_menu_and_the_picture_opens_your_profile(
        cx: &mut TestAppContext,
    ) {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let log = heard.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Picture { heard: log });
        cx.run_until_parked();
        let size = AVATAR.px();
        let origin = PAD + f32::from(Theme::space(1));

        // The middle of the badge, on the picture's bottom-right corner.
        let corner = origin + size - 1.0;
        cx.simulate_click(point(px(corner), px(corner)), gpui::Modifiers::none());
        assert_eq!(*heard.borrow(), ["status"], "the dot alone takes the press");

        let middle = origin + size / 3.0;
        cx.simulate_click(point(px(middle), px(middle)), gpui::Modifiers::none());
        assert_eq!(*heard.borrow(), ["status", "profile"]);

        let tree = crate::a11y_tree::tree(cx);
        assert!(tree.labelled("Your profile").accepts("Click"));
        let dot = tree.labelled("Online. Choose a status");
        assert!(dot.accepts("Click"));
    }

    #[gpui::test]
    fn offline_the_keys_skip_the_statuses(cx: &mut TestAppContext) {
        let (cx, heard) = menu(cx, false);
        cx.simulate_keystrokes("down enter");
        assert_eq!(
            *heard.borrow(),
            [MenuEvent::Chose(StatusAction::EditProfile)]
        );
    }
}
