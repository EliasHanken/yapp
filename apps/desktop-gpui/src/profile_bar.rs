//! The foot of every sidebar, a community's and your own place's: your call while there is
//! one (`call_box.rs`), and under it you. Your picture and your name open your card, the
//! badge on the picture (or a right-click) how you're shown, and the gear Settings.

#[cfg(test)]
mod tests;

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use time::OffsetDateTime;
use yapp_client_core::ConnectionState;
use yapp_domain::{Presence, Status};
use yapp_protocol::profile::StatusTextDto;

use crate::call_box::{INSET, bar_frame, bar_ground};
use crate::icons::Icon;
use crate::lit_faces::Face;
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::status;
use crate::status_sentence::Sentence;
use crate::theme::Theme;
use crate::ui::avatar::{AvatarSize, badge_for, with_status};
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{Edge, Menu, MenuEvent, MenuItem, ShowMenu};
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::voice::speaking_ring;

const PICTURE: AvatarSize = AvatarSize::Message;
/// What's pressed for the badge: more than the badge, which is small.
const BADGE_BUTTON: f32 = 18.0;
/// The status shapes in the menu.
const SHAPE: f32 = 10.0;
/// Before and after what's in the button for your card.
const PAD: f32 = 6.0;

/// Something to choose on the menu of the badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusChoice {
    Show(Presence),
    /// Write what you're up to, on your card.
    Write,
}

/// What the bar says under your name.
#[derive(Debug, PartialEq)]
struct Says {
    words: String,
    /// When that ends: in the tooltip, as the words need the room.
    end: Option<String>,
    color: Hsla,
    /// It's what you wrote yourself.
    yours: bool,
}

impl Says {
    fn line(&self) -> String {
        format!("{}{}", self.words, self.end.as_deref().unwrap_or_default())
    }
}

/// What's wrong with the connection if anything is; else what you're up to, or how you're
/// shown. Nobody sees a sentence while you're invisible, so then it says that.
fn says(
    connection: &ConnectionState,
    mine: Presence,
    shown: Status,
    sentence: Option<Sentence>,
    t: &Theme,
) -> Says {
    let plain = |words: String, color| Says {
        words,
        end: None,
        color,
        yours: false,
    };
    if let Some((words, color)) = crate::call_box::connection_words(connection, t) {
        return plain(words, color);
    }
    match (mine, sentence) {
        (Presence::Invisible, _) => plain(status::choice_label(mine).to_owned(), t.colors.muted),
        (_, Some(Sentence { text, end })) => Says {
            words: text,
            end,
            color: t.colors.soft,
            yours: true,
        },
        (_, None) => plain(status::label(shown).to_owned(), t.colors.muted),
    }
}

fn status_menu(chosen: Presence, writes: bool, t: &Theme) -> Menu<StatusChoice> {
    let menu = Menu::new("status-menu", "Your status").width(208.0);
    let menu = Presence::ALL.into_iter().fold(menu, |menu, presence| {
        let shape = status::badge(status::shape(presence), SHAPE, t.colors.panel, t);
        menu.item(
            MenuItem::new(StatusChoice::Show(presence), status::choice_label(presence))
                .lead(shape)
                .checked(presence == chosen),
        )
    });
    match writes {
        true => menu
            .separator()
            .item(MenuItem::new(StatusChoice::Write, "What you're up to…").icon(Icon::Edit)),
        false => menu,
    }
}

impl Shell {
    /// The foot of a sidebar, one box: your call and what you play, while there's either, and
    /// you under it.
    pub(crate) fn render_foot(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let call = self.render_call_rows(window, cx);
        let between = call.is_some().then(|| {
            let line = div().h(px(1.0)).bg(self.theme.colors.line);
            line.mx(px(-INSET)).mb(px(INSET))
        });
        let frame = bar_frame(&self.theme)
            .children(call)
            .children(between)
            .children(self.render_profile_bar(cx))
            .children(self.render_box_panel(cx));
        div()
            .debug_selector(|| "foot".into())
            .relative()
            .flex_none()
            .p(Theme::space(2))
            .child(self.profile_card.watch_foot())
            .child(frame)
    }

    /// You; not in the offline fixture, which is nobody.
    fn render_profile_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.fixture {
            return None;
        }
        let t = self.theme;
        let sentence = self.my_sentence();
        self.my_sentence_ends
            .follow(sentence.as_ref().and_then(|s| s.clear_at), cx);
        let now = OffsetDateTime::now_utc();
        let sentence = sentence.map(|s| Sentence::new(s.text, s.clear_at, false, now));
        let shown = self.shown_status();
        let says = says(
            self.shown_connection(),
            self.client.my_presence(),
            shown,
            sentence,
            &t,
        );
        let card = self.render_card_button(&says, cx);
        let you = div()
            .id("you")
            .relative()
            .flex_1()
            .min_w_0()
            .child(card)
            .child(self.render_status_button(shown, cx))
            .children(self.render_status_menu(cx))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::status_right_clicked))
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                this.status_menu.keyed((), window, cx);
                cx.notify();
            }));
        Some(
            div()
                .debug_selector(|| "profile-bar".into())
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .child(you)
                .child(self.render_gear(cx))
                .into_any_element(),
        )
    }

    /// Your picture with your status on it. What presses the badge lies over it
    /// ([`Self::render_status_button`]).
    fn your_face(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let picture = self.render_avatar(&self.client.user(), PICTURE.px(), cx);
        let picture = self.with_your_status(picture);
        self.lit_faces.note(Face::You, picture).into_any_element()
    }

    /// The same, lit, while you speak in your call.
    pub(crate) fn render_lit_you(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let me = self.client.user_id();
        let level = self.speaking_level(me, cx)?;
        let picture = self.render_avatar(&self.client.user(), PICTURE.px(), cx);
        let lit = speaking_ring(picture, PICTURE.px(), Some(level), self.voice_ring(me));
        let lit = div().size_full().child(self.with_your_status(lit));
        Some(lit.debug_selector(|| "lit-you".into()).into_any_element())
    }

    fn with_your_status(&self, picture: AnyElement) -> AnyElement {
        let t = &self.theme;
        with_status(picture, PICTURE, self.shown_status(), bar_ground(t), t)
    }

    /// Your picture, your name and what's said of you under it: one button, for your card.
    fn render_card_button(&mut self, says: &Says, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let name = self.client.user().display_name;
        let words = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .line_height(px(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .child(
                div()
                    .truncate()
                    .text_color(says.color)
                    .text_size(px(t.size.caption))
                    .line_height(px(15.0))
                    .child(says.words.clone()),
            );
        self.card_button(&name, says, cx)
            .child(self.your_face(cx))
            .child(words)
    }

    /// The button that opens your card, for what's in it.
    fn card_button(&self, name: &str, says: &Says, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let shown = match self.client.my_presence() {
            Presence::Invisible => status::choice_label(Presence::Invisible),
            _ => status::label(self.shown_status()),
        };
        let line = says.line();
        let (said, tip) = match says.yours {
            true => (
                format!("{name}, {shown}, {line}"),
                format!("{shown} · {line}"),
            ),
            // Without the seconds left, which would be read out as they go.
            false => {
                let line = line.split(" · ").next().unwrap_or_default();
                (format!("{name}, {line}"), "Your profile".to_owned())
            }
        };
        reachable(div().id("your-profile"))
            .debug_selector(|| "your-profile".into())
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{said}. Your profile")))
            .tip(Tooltip::builder(tip, t))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .pl(px(PAD))
            .pr(px(PAD))
            .py(px(4.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(|this, click, window, cx| {
                let pressed = crate::popover::pressed_at(click);
                this.toggle_your_card(Opener::ProfileBar, pressed, window, cx)
            }))
    }

    /// Over the badge on your picture: how you're shown, to change.
    fn render_status_button(&self, shown: Status, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let badge = badge_for(PICTURE.px());
        // On the middle of the badge, wherever the row's height puts the picture.
        let out = BADGE_BUTTON / 2.0 - badge.dot / 2.0 - 1.0;
        let label = match self.client.my_presence() {
            Presence::Invisible => status::choice_label(Presence::Invisible),
            _ => status::label(shown),
        };
        let button = reachable(div().id("your-status"))
            .debug_selector(|| "your-status".into())
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Your status: {label}")))
            .aria_expanded(self.status_menu.target().is_some())
            .tip(Tooltip::builder("Change your status", t))
            // Not also a press on your picture.
            .occlude()
            .size(px(BADGE_BUTTON))
            .rounded_full()
            .cursor_pointer()
            .border_1()
            .border_color(gpui::transparent_black())
            .hover(|s| s.border_color(c.muted))
            .focus_visible(|s| s.border_2().border_color(c.focus_ring))
            .on_click(cx.listener(|this, click, window, cx| {
                this.status_menu.button_clicked((), click, window, cx);
                cx.notify();
            }))
            // It hides the row under it, which does this too.
            .on_mouse_down(MouseButton::Right, cx.listener(Self::status_right_clicked));
        div()
            .id("your-status-place")
            .absolute()
            .left(px(PAD + 1.0 + PICTURE.px() - BADGE_BUTTON + out))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .child(
                div()
                    .mt(px(PICTURE.px() - BADGE_BUTTON + 2.0 * out))
                    .child(button),
            )
    }

    fn status_right_clicked(
        &mut self,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status_menu.right_clicked((), press, window, cx);
        cx.notify();
    }

    fn render_status_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.status_menu.target()?;
        let writes = self.client.server_has_profile_extras();
        self.status_menu.render_along(
            Edge::LeftAbove,
            status_menu(self.chosen_presence(), writes, &self.theme),
            |this: &mut Self| &mut this.status_menu,
            |this, event, window, cx| {
                cx.notify();
                let choice = match event {
                    MenuEvent::Chose(choice) => Some(choice),
                    MenuEvent::Dismissed => None,
                    MenuEvent::Opened(_) | MenuEvent::PressedOutside(_) => return,
                };
                this.status_menu.close(window, cx);
                match choice {
                    Some(StatusChoice::Show(presence)) => this.set_presence(presence, cx),
                    Some(StatusChoice::Write) => this.write_status(window, cx),
                    None => {}
                }
            },
            &self.theme,
            cx,
        )
    }

    /// Settings, with a dot while an update waits.
    fn render_gear(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let dot = crate::updates::dot(cx);
        let name = match dot {
            true => "Settings, an update is waiting",
            false => "Settings",
        };
        let gear = IconButton::new("open-settings", Icon::Settings, name)
            .shortcut(crate::keys::SETTINGS.shown())
            .build(&t)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)));
        let dot = dot.then(|| {
            div()
                .debug_selector(|| "settings-dot".into())
                .absolute()
                .top(px(3.0))
                .right(px(3.0))
                .child(crate::updates::quiet_dot(&t))
        });
        div().relative().flex_none().child(gear).children(dot)
    }

    /// Your status sentence while it shows, on a server with them.
    fn my_sentence(&self) -> Option<StatusTextDto> {
        (self.client.server_has_profile_extras())
            .then(|| self.client.status_text_of(self.client.user_id()))
            .flatten()
    }
}
