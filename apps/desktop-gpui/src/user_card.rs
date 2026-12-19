//! The profile bar at the bottom of the sidebar, a pill (docs/plans/2026-12-19-identity-and-settings.md):
//! your picture in its presence ring (the ring and picture open the status menu), your
//! name with your status as a word in its colour (they open your profile card, #145),
//! and the Settings gear.

use gpui::{
    Anchor, AnyElement, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseDownEvent, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, point, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ConnectionState;
use yapp_domain::{Presence, Status};

use crate::icons::Icon;
use crate::popover;
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::status;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::focus::reachable;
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
        let picture = self.render_avatar(&me, AVATAR.px(), cx);
        let shown = if self.fixture {
            Status::Offline
        } else {
            self.client.my_status()
        };
        let (caption, caption_color) = caption(&self.connection, self.fixture, mine, shown, &t);
        let open = self.status_menu.is_open();
        let face = self.render_status_ring(picture, shown, cx);
        let profile = div()
            .id("profile-button")
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{}, {caption}. Your profile",
                me.display_name
            )))
            .when(!self.fixture, reachable)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .p(px(3.0))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(!self.fixture, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(c.hover))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .on_click(cx.listener(move |this, click, window, cx| {
                        this.status_menu.close();
                        let me = this.client.user();
                        this.toggle_profile_card(me, Opener::ProfileBar, click, window, cx)
                    }))
            })
            .child(face)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(me.display_name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.size.caption))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(caption_color)
                            .child(caption),
                    ),
            );
        let pill = div()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .p(px(3.0))
            .rounded(px(t.radius.xl))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .shadow_sm()
            .child(profile)
            .when(!self.fixture, |d| {
                let dot = crate::updates::dot(cx);
                d.child(
                    div()
                        .relative()
                        .child(
                            IconButton::new(
                                "open-settings",
                                Icon::Settings,
                                if dot {
                                    "Settings, an update is waiting"
                                } else {
                                    "Settings"
                                },
                            )
                            .shortcut("mod-,")
                            .build(&t)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.status_menu.close();
                                    this.toggle_settings(window, cx)
                                },
                            )),
                        )
                        .when(dot, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(3.0))
                                    .right(px(3.0))
                                    .child(crate::updates::quiet_dot(&t)),
                            )
                        }),
                )
            });
        div()
            .relative()
            .p(Theme::space(2))
            .child(pill)
            // The menu floats above the window from the bar's top-left corner, so the
            // sidebar's width and edge don't box it in; it stays inside the window.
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

    /// Your picture in its presence ring: it opens the status menu. While you talk the
    /// ring lights in the accent and glows with your voice, as faces in voice do.
    fn render_status_ring(
        &self,
        picture: AnyElement,
        shown: Status,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let level = self.speaking_level(self.client.user_id());
        let ring = match level {
            Some(_) => Some(c.accent),
            None => crate::avatar::presence_ring(shown, &t),
        };
        let size = AVATAR.px();
        let reach = crate::avatar::Ring::for_size(size).reach();
        let ringed = crate::avatar::ringed(picture, size, ring, None)
            .when_some(level, |d, level| {
                d.shadow(vec![crate::voice::speaking_glow(level, &t)])
            });
        div()
            .id("status-button")
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{}. Choose a status",
                status::label(shown)
            )))
            .when(!self.fixture, reachable)
            .flex_none()
            .rounded(px(crate::avatar::corner(size) + reach + 1.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(!self.fixture, |d| {
                d.cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .on_click(cx.listener(|this, click, window, cx| {
                        // The pill around it opens your profile; this press is the ring's.
                        cx.stop_propagation();
                        this.status_menu.clicked(popover::pressed_at(click));
                        this.presence_error = None;
                        if this.status_menu.is_open() {
                            this.status_menu_keys.opened(window, cx);
                        }
                        cx.notify();
                    }))
            })
            .child(ringed)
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

/// What the bar says under your name, and in what colour: a connection problem if there
/// is one, else your status as a word in its colour ("Do not disturb" in red).
fn caption(
    connection: &ConnectionState,
    fixture: bool,
    mine: Presence,
    shown: Status,
    t: &Theme,
) -> (String, Hsla) {
    let c = t.colors;
    if fixture {
        return ("Offline fixture".to_owned(), c.muted);
    }
    match connection {
        ConnectionState::Online if mine == Presence::Invisible => {
            (status::choice_label(mine).to_owned(), c.muted)
        }
        ConnectionState::Online => (status::label(shown).to_owned(), status::color(shown, t)),
        ConnectionState::Connecting => ("Connecting…".to_owned(), c.muted),
        ConnectionState::Offline { retry_in_ms } => (
            format!("Offline · retrying in {} s", retry_in_ms.div_ceil(1000)),
            c.warning,
        ),
        ConnectionState::AuthExpired => ("Session expired".to_owned(), c.danger),
    }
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

    #[test]
    fn the_bar_says_your_status_as_a_word_in_its_colour() {
        let t = Theme::load(false);
        let c = t.colors;
        let online = ConnectionState::Online;
        let say = |mine, shown| caption(&online, false, mine, shown, &t);
        assert_eq!(
            say(Presence::Online, Status::Online),
            ("Online".into(), c.success)
        );
        assert_eq!(
            say(Presence::Online, Status::Idle),
            ("Idle".into(), c.warning),
            "idle on its own"
        );
        assert_eq!(
            say(Presence::Idle, Status::Idle),
            ("Idle".into(), c.warning)
        );
        assert_eq!(
            say(Presence::DoNotDisturb, Status::DoNotDisturb),
            ("Do not disturb".into(), c.danger)
        );
        assert_eq!(
            say(Presence::Invisible, Status::Offline),
            ("Invisible".into(), c.muted)
        );
    }

    #[test]
    fn a_connection_problem_is_said_before_your_status() {
        let t = Theme::load(true);
        let c = t.colors;
        let say = |connection: ConnectionState| {
            caption(&connection, false, Presence::Online, Status::Online, &t)
        };
        assert_eq!(
            say(ConnectionState::Connecting),
            ("Connecting…".into(), c.muted)
        );
        assert_eq!(
            say(ConnectionState::Offline { retry_in_ms: 1500 }),
            ("Offline · retrying in 2 s".into(), c.warning)
        );
        assert_eq!(
            say(ConnectionState::AuthExpired),
            ("Session expired".into(), c.danger)
        );
        assert_eq!(
            caption(
                &ConnectionState::Online,
                true,
                Presence::Online,
                Status::Offline,
                &t
            ),
            ("Offline fixture".into(), c.muted)
        );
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
