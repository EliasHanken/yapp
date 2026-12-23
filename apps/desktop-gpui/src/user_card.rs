//! The profile bar at the bottom of the sidebar, a pill (docs/plans/2026-12-19-identity-and-settings.md):
//! your picture in its presence ring (the ring and picture open the status menu), your
//! name with your status sentence, or else your status as a word, in its colour (they
//! open your profile card, #145), and the Settings gear. On a server with sentences the
//! status menu offers Set a status… (a small editor, `status_editor`) and Clear status.

use gpui::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, Context, Div, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ConnectionState;
use yapp_domain::{Presence, Status};
use yapp_protocol::profile::StatusTextDto;

use crate::icons::Icon;
use crate::lit_faces::Face;
use crate::popover;
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::status;
use crate::status_editor::{StatusEditor, StatusEditorEvent};
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{self, Menu, MenuEvent, MenuItem};
use crate::ui::tooltip::Tooltip;

const AVATAR: AvatarSize = AvatarSize::Message;
/// How far the profile button's content sits from its edge (padding and border): where
/// the ring is drawn over it.
const PILL_INSET: f32 = 4.0;
/// The status menu's width: wider than the sidebar can be, so its hints stay on one line.
const MENU_WIDTH: f32 = 264.0;

/// What the status menu's items do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusAction {
    Choose(Presence),
    /// Open the editor for your status sentence.
    SetSentence,
    ClearSentence,
    EditProfile,
}

/// What the status menu offers for a status sentence: nothing on a server without them,
/// else Set a status (showing yours, if set) and Clear status while one is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SentenceItems<'a> {
    None,
    Offered(Option<&'a str>),
}

impl Shell {
    pub(crate) fn render_user_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user();
        let connected = self.connection == ConnectionState::Online;
        let mine = self.client.my_presence();
        let colour = self.client.my_colour();
        let picture = self.render_avatar_in(&me, AVATAR.px(), colour, cx);
        let shown = if self.fixture {
            Status::Offline
        } else {
            self.client.my_status()
        };
        let sentence = self.my_sentence();
        let ends = sentence.as_ref().and_then(|s| s.clear_at);
        self.my_sentence_ends.follow(ends, cx);
        let (caption, caption_color) = caption(
            &self.connection,
            self.fixture,
            mine,
            shown,
            sentence.as_ref().map(|s| s.text.as_str()),
            &t,
        );
        let open = self.status_menu.is_open() || self.status_editor.is_some();
        let ringed = self.render_status_ring(picture, shown, None);
        let ringed = self.lit_faces.note(Face::Yours, ringed);
        // The sentence takes the word's place: the word is still said, and shown on
        // hover, so the status never rests on colour alone.
        let word = sentence
            .as_ref()
            .filter(|s| s.text == caption)
            .map(|_| status::label(shown));
        let said = match word {
            Some(word) => format!("{}, {word}, {caption}. Your profile", me.display_name),
            None => format!("{}, {caption}. Your profile", me.display_name),
        };
        let face = PillFace {
            name: me.display_name.clone(),
            said,
            tooltip: word.map(|word| format!("{word} · {caption}")),
            caption,
            caption_color,
            ring_label: format!("{}. Choose a status", status::label(shown)),
            interactive: !self.fixture,
        };
        let profile = pill_face(
            face,
            ringed,
            cx.listener(move |this, click, window, cx| {
                this.status_menu.close();
                let me = this.client.user();
                this.toggle_profile_card(me, Opener::ProfileBar, click, window, cx)
            }),
            cx.listener(|this, click, window, cx| {
                this.status_menu.clicked(popover::pressed_at(click));
                this.presence_error = None;
                if this.status_menu.is_open() {
                    this.status_menu_keys.opened(window, cx);
                }
                cx.notify();
            }),
            &t,
        );
        let pill = div()
            .debug_selector(|| "user-bar".to_owned())
            .relative()
            .child(self.profile_card.watch_bar())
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
                            .shortcut(crate::keys::SETTINGS.shown())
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
            // sidebar's width and edge don't box it in; it stays inside the window. The
            // sentence's editor takes its place.
            .when(open, |d| {
                let menu = match self.render_status_editor(cx) {
                    Some(editor) => editor,
                    None => self.render_status_menu(connected, cx),
                };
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

    /// Your picture in its presence ring. While you talk, this loud (`level`), the ring
    /// lights in your colour (the accent without one) and glows with your voice, as faces
    /// in voice do.
    fn render_status_ring(&self, picture: AnyElement, shown: Status, level: Option<f32>) -> Div {
        let t = self.theme;
        let voice = self.voice_ring(self.client.user_id());
        let ring = match level {
            Some(_) => Some(voice),
            None => crate::avatar::presence_ring(shown, &t),
        };
        crate::avatar::ringed(picture, AVATAR.px(), ring).when_some(level, |d, level| {
            d.shadow(vec![crate::voice::speaking_glow(level, voice)])
        })
    }

    /// Your picture on the bar while you talk, to draw over it (`lit_faces.rs`).
    pub(crate) fn render_my_lit_face(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let me = self.client.user();
        let level = self.speaking_level(me.id, cx)?;
        let colour = self.client.my_colour();
        let picture = self.render_avatar_in(&me, AVATAR.px(), colour, cx);
        let lit = self.render_status_ring(picture, self.client.my_status(), Some(level));
        Some(
            lit.debug_selector(|| "lit-yours".to_owned())
                .into_any_element(),
        )
    }

    /// Above the bar: the four statuses, the one you chose ticked, and Edit profile.
    fn render_status_menu(&self, connected: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = self.theme.colors;
        let note = match (&self.presence_error, connected) {
            (Some(e), _) => Some((e.clone(), c.danger)),
            (None, false) => Some(("Connect to change your status.".to_owned(), c.muted)),
            (None, true) => None,
        };
        let sentence = self.my_sentence();
        let items = match self.sentence_offered() {
            true => SentenceItems::Offered(sentence.as_ref().map(|s| s.text.as_str())),
            false => SentenceItems::None,
        };
        status_menu(
            self.client.my_presence(),
            connected,
            note,
            items,
            &self.theme,
        )
        .build(
            &self.status_menu_keys,
            |this: &mut Self| &mut this.status_menu_keys,
            |this, event, window, cx| match event {
                MenuEvent::Chose(StatusAction::Choose(p)) => this.choose_presence(p, window, cx),
                MenuEvent::Chose(StatusAction::SetSentence) => this.open_status_editor(window, cx),
                MenuEvent::Chose(StatusAction::ClearSentence) => this.clear_sentence(window, cx),
                MenuEvent::Chose(StatusAction::EditProfile) => {
                    this.close_status_menu(window, cx);
                    this.toggle_settings(window, cx)
                }
                MenuEvent::Back | MenuEvent::Dismissed => this.close_status_menu(window, cx),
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

    /// Whether the status menu offers a status sentence: on a server with them.
    fn sentence_offered(&self) -> bool {
        !self.fixture && self.client.server_has_profile_extras()
    }

    /// Your status sentence while it shows, on a server with them.
    fn my_sentence(&self) -> Option<StatusTextDto> {
        self.sentence_offered()
            .then(|| self.client.status_text_of(self.client.user_id()))
            .flatten()
    }

    /// The status menu gives way to the sentence's editor, the keys in its field.
    pub(crate) fn open_status_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status_menu.close();
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let editor = cx.new(|cx| StatusEditor::new(rt, client, theme, window, cx));
        let sub = cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
            StatusEditorEvent::Done | StatusEditorEvent::Dismiss => {
                this.close_status_editor(window, cx)
            }
        });
        self.status_editor = Some((editor, sub));
        cx.notify();
    }

    /// Close the sentence's editor, if it's open, and give the keys back to the composer.
    pub(crate) fn close_status_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status_editor.take().is_some() {
            self.focus_composer(window, cx);
            cx.notify();
        }
    }

    /// The sentence's editor where the menu was, closing on a press outside it.
    fn render_status_editor(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (editor, _) = self.status_editor.as_ref()?;
        Some(
            div()
                .id("status-editor-float")
                .occlude()
                .child(editor.clone())
                .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_status_editor(window, cx)
                })),
        )
    }

    /// Clear your sentence from the menu; the menu closes once the server has it, and
    /// stays open with the reason if it didn't take.
    fn clear_sentence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.clear_status_text().await.map(|_| ()) });
        self.after_status_change(job, window, cx);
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
        self.after_status_change(job, window, cx);
    }

    /// Close the menu once `job` (a change from it) is done, or say why it didn't take.
    fn after_status_change(
        &mut self,
        job: tokio::task::JoinHandle<Result<(), yapp_client_core::ClientError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
/// is one, else your status sentence or, without one, your status as a word, in its
/// colour ("Do not disturb" in red). Invisible says so, as no one sees a sentence then.
fn caption(
    connection: &ConnectionState,
    fixture: bool,
    mine: Presence,
    shown: Status,
    sentence: Option<&str>,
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
        ConnectionState::Online => (
            crate::status_sentence::shown(sentence, shown),
            status::color(shown, t),
        ),
        ConnectionState::Connecting => ("Connecting…".to_owned(), c.muted),
        ConnectionState::Offline { retry_in_ms } => (
            format!("Offline · retrying in {} s", retry_in_ms.div_ceil(1000)),
            c.warning,
        ),
        ConnectionState::AuthExpired => ("Session expired".to_owned(), c.danger),
    }
}

/// What the pill's face says: your name and caption, and the names its two buttons
/// have for a screen reader.
struct PillFace {
    name: String,
    /// The profile button's accessible name.
    said: String,
    /// The status word on hover, while a sentence takes its place.
    tooltip: Option<String>,
    caption: String,
    caption_color: Hsla,
    /// The status ring's accessible name.
    ring_label: String,
    /// Off in the offline fixture: nothing to press.
    interactive: bool,
}

/// The pill's face: your picture in its ring (`ringed`), which opens the status menu
/// (`on_status`), and your name and caption, which open your card (`on_profile`).
///
/// The two are sibling buttons, the ring drawn over the profile button's start where a
/// gap is kept for it. Never one inside the other: a screen reader presses a button by
/// clicking its centre, and a ring inside the profile button got the profile's press.
fn pill_face(
    face: PillFace,
    ringed: Div,
    on_profile: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_status: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    t: &Theme,
) -> AnyElement {
    let c = t.colors;
    let size = AVATAR.px();
    let reach = crate::avatar::Ring::for_size(size).reach();
    let ring = div()
        .id("status-button")
        .role(Role::Button)
        .aria_label(SharedString::from(face.ring_label))
        .when(face.interactive, reachable)
        .flex_none()
        .rounded(px(crate::avatar::corner(size) + reach + 1.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .when(face.interactive, |d| {
            d.cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(move |click, window, cx| {
                    // The pill around it opens your profile; this press is the ring's.
                    cx.stop_propagation();
                    on_status(click, window, cx)
                })
        })
        .child(ringed);
    // The ring button's whole footprint: the picture, its ring and the focus border.
    let ring_side = size + 2.0 * reach + 2.0;
    let profile = div()
        .id("profile-button")
        .role(Role::Button)
        .aria_label(SharedString::from(face.said))
        .when_some(face.tooltip, |d, tip| d.tooltip(Tooltip::builder(tip, *t)))
        .when(face.interactive, reachable)
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .p(px(PILL_INSET - 1.0))
        .rounded(px(t.radius.lg))
        .border_1()
        .border_color(gpui::transparent_black())
        .when(face.interactive, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(on_profile)
        })
        // The ring's room: it's drawn here, over the button, by the container below.
        .child(div().flex_none().size(px(ring_side)))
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
                        .child(face.name),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(t.size.caption))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(face.caption_color)
                        .child(face.caption),
                ),
        );
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .child(profile)
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(PILL_INSET))
                .flex()
                .items_center()
                .child(ring),
        )
        .into_any_element()
}

/// The status menu: the four statuses, `mine` ticked, then `note` (a problem or a hint),
/// what it offers for a status `sentence`, and Edit profile. While not `connected` the
/// statuses and sentences can't be chosen.
fn status_menu(
    mine: Presence,
    connected: bool,
    note: Option<(String, Hsla)>,
    sentence: SentenceItems<'_>,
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
    let menu = match sentence {
        SentenceItems::None => menu,
        SentenceItems::Offered(set) => {
            let offer = MenuItem::new(StatusAction::SetSentence, "Set a status…")
                .icon(Icon::Emoji)
                .enabled(connected);
            let menu = menu.separator().item(match set {
                Some(text) => offer.detail(text.to_owned()),
                None => offer,
            });
            match set {
                Some(_) => menu.item(
                    MenuItem::new(StatusAction::ClearSentence, "Clear status")
                        .icon(Icon::Close)
                        .enabled(connected),
                ),
                None => menu,
            }
        }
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
        /// None: the server has no sentences; Some: the sentence set, if one is.
        sentence: Option<Option<&'static str>>,
        keys: MenuState,
        heard: Rc<RefCell<Vec<MenuEvent<StatusAction>>>>,
    }

    impl Render for StatusMenu {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let heard = self.heard.clone();
            let items = match self.sentence {
                None => SentenceItems::None,
                Some(set) => SentenceItems::Offered(set),
            };
            div().size_full().child(
                status_menu(Presence::Online, self.connected, None, items, &t).build(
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
        menu_with(cx, connected, None)
    }

    fn menu_with<'a>(
        cx: &'a mut TestAppContext,
        connected: bool,
        sentence: Option<Option<&'static str>>,
    ) -> (&'a mut gpui::VisualTestContext, Heard) {
        cx.update(crate::keys::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| StatusMenu {
            connected,
            sentence,
            keys: MenuState::new(cx),
            heard: log,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    /// The pill's face alone, as the bar draws it, with its two buttons.
    struct Face;

    impl Render for Face {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let picture = div().size(px(AVATAR.px())).into_any_element();
            let face = PillFace {
                name: "Ada".into(),
                said: "Ada, Online. Your profile".into(),
                tooltip: None,
                caption: "Online".into(),
                caption_color: t.colors.success,
                ring_label: "Online. Choose a status".into(),
                interactive: true,
            };
            let ringed = crate::avatar::ringed(picture, AVATAR.px(), Some(t.colors.success));
            div()
                .w(px(240.0))
                .child(pill_face(face, ringed, |_, _, _| {}, |_, _, _| {}, &t))
        }
    }

    /// Whether `inner` is somewhere under `outer` in the tree.
    fn is_under(tree: &crate::a11y_tree::A11yTree, outer: &str, inner: &str) -> bool {
        let mut stack = vec![tree.labelled(outer).clone()];
        while let Some(node) = stack.pop() {
            for child in tree.children_of(&node) {
                if child.label.as_deref() == Some(inner) {
                    return true;
                }
                stack.push(child.clone());
            }
        }
        false
    }

    #[gpui::test]
    fn the_status_ring_and_the_profile_are_two_buttons_side_by_side(cx: &mut TestAppContext) {
        // A screen reader presses a button with a click at its centre: a button inside
        // another would get the outer one's press.
        let (_, cx) = cx.add_window_view(|_, _| Face);
        let tree = crate::a11y_tree::tree(cx);
        let (profile, ring) = ("Ada, Online. Your profile", "Online. Choose a status");
        assert!(has_label(&tree, profile) && has_label(&tree, ring));
        assert_eq!(tree.labelled(profile).role, "Button");
        assert_eq!(tree.labelled(ring).role, "Button");
        assert!(
            !is_under(&tree, profile, ring),
            "the ring is not inside the profile"
        );
        assert!(
            !is_under(&tree, ring, profile),
            "nor the profile inside the ring"
        );
    }

    fn has_label(tree: &crate::a11y_tree::A11yTree, label: &str) -> bool {
        tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
    }

    #[test]
    fn the_bar_says_your_status_as_a_word_in_its_colour() {
        let t = Theme::load(false);
        let c = t.colors;
        let online = ConnectionState::Online;
        let say = |mine, shown| caption(&online, false, mine, shown, None, &t);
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
            caption(
                &connection,
                false,
                Presence::Online,
                Status::Online,
                Some("Focusing"),
                &t,
            )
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
                None,
                &t
            ),
            ("Offline fixture".into(), c.muted)
        );
    }

    #[test]
    fn your_sentence_shows_in_your_status_colour_in_place_of_the_word() {
        for dark in [false, true] {
            let t = Theme::load(dark);
            let c = t.colors;
            let online = ConnectionState::Online;
            let say = |mine, shown, sentence| caption(&online, false, mine, shown, sentence, &t);
            assert_eq!(
                say(
                    Presence::DoNotDisturb,
                    Status::DoNotDisturb,
                    Some("Focusing until 17:00")
                ),
                ("Focusing until 17:00".into(), c.danger)
            );
            assert_eq!(
                say(Presence::DoNotDisturb, Status::DoNotDisturb, None),
                ("Do not disturb".into(), c.danger),
                "none: the word"
            );
            assert_eq!(
                say(Presence::Invisible, Status::Offline, Some("Focusing")),
                ("Invisible".into(), c.muted),
                "invisible, no one sees it: the bar says so instead"
            );
        }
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

    fn item_names(cx: &mut gpui::VisualTestContext) -> Vec<String> {
        let tree = crate::a11y_tree::tree(cx);
        tree.with_role("MenuItemRadio")
            .into_iter()
            .chain(tree.with_role("MenuItem"))
            .map(|i| i.label.clone().unwrap_or_default())
            .collect()
    }

    #[gpui::test]
    fn with_sentences_the_menu_offers_to_set_one(cx: &mut TestAppContext) {
        let (cx, heard) = menu_with(cx, true, Some(None));
        let names = item_names(cx);
        assert!(names.contains(&"Set a status…".to_owned()), "{names:?}");
        assert!(
            !names.contains(&"Clear status".to_owned()),
            "nothing to clear: {names:?}"
        );
        cx.simulate_keystrokes("up up enter");
        assert_eq!(
            heard.borrow().last(),
            Some(&MenuEvent::Chose(StatusAction::SetSentence))
        );
    }

    #[gpui::test]
    fn a_sentence_set_shows_in_the_menu_with_clear_status(cx: &mut TestAppContext) {
        let (cx, heard) = menu_with(cx, true, Some(Some("Focusing until 17:00")));
        let names = item_names(cx);
        assert!(names.contains(&"Clear status".to_owned()), "{names:?}");
        cx.simulate_keystrokes("up up enter");
        assert_eq!(
            heard.borrow().last(),
            Some(&MenuEvent::Chose(StatusAction::ClearSentence))
        );
    }

    #[gpui::test]
    fn without_sentences_the_menu_is_as_before(cx: &mut TestAppContext) {
        let (cx, _) = menu_with(cx, true, None);
        let names = item_names(cx);
        assert!(!names.iter().any(|n| n.contains("status")), "{names:?}");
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
