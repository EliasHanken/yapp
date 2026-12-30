//! The bar at the bottom of the sidebar, one frame (docs/plans/2026-12-19-identity-and-settings.md):
//! you, and while you're in voice your call over you (`voice.rs`). Your picture in its
//! presence ring, your name, and what you're up to or else your status as a word, are one
//! button: it opens your card, where you change them. The Settings gear is beside it.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::ConnectionState;
use yapp_domain::{Presence, Status};
use yapp_protocol::profile::StatusTextDto;

use crate::icons::Icon;
use crate::lit_faces::Face;
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::status;
use crate::status_sentence::Sentence;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::tooltip::Tooltip;

const AVATAR: AvatarSize = AvatarSize::Message;
/// The size of the status shape before the words.
const SHAPE: f32 = 8.0;
/// The frame's padding.
const INSET: f32 = 3.0;

impl Shell {
    pub(crate) fn render_user_card(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user();
        let picture = self.render_avatar(&me, AVATAR.px(), cx);
        let shown = if self.fixture {
            Status::Offline
        } else {
            self.shown_status()
        };
        let sentence = self.my_sentence();
        let ends = sentence.as_ref().and_then(|s| s.clear_at);
        self.my_sentence_ends.follow(ends, cx);
        let line = sentence.map(|s| Sentence::line_of(&s, OffsetDateTime::now_utc()));
        let ringed = self.render_status_ring(picture, shown, None);
        let ringed = self.lit_faces.note(Face::Yours, ringed);
        let caption = caption(
            self.shown_connection(),
            self.fixture,
            self.client.my_presence(),
            shown,
            line.as_deref(),
            &t,
        );
        let you = you(
            &me.display_name,
            caption,
            ringed,
            !self.fixture,
            cx.listener(move |this, click, window, cx| {
                let me = this.client.user();
                this.toggle_profile_card(me, Opener::ProfileBar, click, window, cx)
            }),
            &t,
        );
        let row = div()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .child(you)
            .when(!self.fixture, |d| d.child(self.render_gear(cx)));
        // Your call and you share the frame, a hairline from edge to edge between them.
        let call = self.render_call_on_bar(window, cx);
        let call = call.map(|call| {
            let line = div().h(px(1.0)).mx(px(-INSET)).mb(px(INSET)).bg(c.line);
            div().flex().flex_col().child(call).child(line)
        });
        let frame = bar_frame(&t)
            .debug_selector(|| "user-bar".to_owned())
            .child(self.profile_card.watch_bar())
            .children(call)
            .children(self.render_playing(cx))
            .child(row);
        div()
            .flex_none()
            .p(Theme::space(2))
            .child(frame)
            .into_any_element()
    }

    /// Your call as the bar has it; one you left by yourself has its place until you've seen
    /// that.
    pub(crate) fn render_call_on_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        (self.render_voice_bar(window, cx)).or_else(|| self.render_left_alone(cx))
    }

    /// The bar without you in it, for your place: your call and what you play, while there's
    /// either.
    pub(crate) fn render_your_call(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let call = self.render_call_on_bar(window, cx);
        let playing = self.render_playing(cx);
        let any = call.is_some() || playing.is_some();
        any.then(|| bar_frame(&self.theme).children(call).children(playing))
    }

    /// The Settings gear, with a dot while an update waits.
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
        div().relative().child(gear).when(dot, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(3.0))
                    .right(px(3.0))
                    .child(crate::updates::quiet_dot(&t)),
            )
        })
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
        let picture = self.render_avatar(&me, AVATAR.px(), cx);
        let lit = self.render_status_ring(picture, self.shown_status(), Some(level));
        Some(
            lit.debug_selector(|| "lit-yours".to_owned())
                .into_any_element(),
        )
    }

    /// Your status sentence while it shows, on a server with them.
    fn my_sentence(&self) -> Option<StatusTextDto> {
        (!self.fixture && self.client.server_has_profile_extras())
            .then(|| self.client.status_text_of(self.client.user_id()))
            .flatten()
    }
}

/// The bar's frame.
pub(crate) fn bar_frame(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .relative()
        .flex()
        .flex_col()
        .p(px(INSET))
        .rounded(px(t.radius.xl))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .shadow_sm()
}

/// What the bar says under your name.
#[derive(Debug, PartialEq)]
struct Caption {
    /// Your status as a shape, where the words don't say it.
    shape: Option<Status>,
    /// Your status as a word, where neither the words nor a shape of a known colour do.
    word: Option<&'static str>,
    text: String,
    color: Hsla,
}

/// A connection problem if there is one; else what you're up to or, without that, your
/// status as a word, in plain text with your status as a shape before it. Someone who is
/// Online and says what they're up to needs no shape. Invisible says so, as no one sees a
/// sentence then.
fn caption(
    connection: &ConnectionState,
    fixture: bool,
    mine: Presence,
    shown: Status,
    sentence: Option<&str>,
    t: &Theme,
) -> Caption {
    let c = t.colors;
    let only = |text: String, color| Caption {
        shape: None,
        word: None,
        text,
        color,
    };
    if fixture {
        return only("Offline fixture".to_owned(), c.muted);
    }
    match connection {
        ConnectionState::Online => {
            let sentence = sentence.filter(|_| mine != Presence::Invisible);
            let word = match mine {
                Presence::Invisible => status::choice_label(mine),
                _ => status::label(shown),
            };
            let told = shown == Status::Online && sentence.is_some();
            Caption {
                shape: (!told && shown != Status::Unknown).then_some(shown),
                word: sentence.map(|_| word),
                text: sentence.unwrap_or(word).to_owned(),
                color: c.soft,
            }
        }
        without => {
            let (text, color) = connection_words(without, t).unwrap_or_default();
            only(text, color)
        }
    }
}

/// What's said of a `connection` that isn't there, and in which colour.
pub(crate) fn connection_words(connection: &ConnectionState, t: &Theme) -> Option<(String, Hsla)> {
    let c = t.colors;
    match connection {
        ConnectionState::Online => None,
        ConnectionState::Connecting => Some(("Connecting…".to_owned(), c.muted)),
        ConnectionState::Offline { retry_in_ms } => {
            let seconds = retry_in_ms.div_ceil(1000);
            Some((format!("Offline · retrying in {seconds} s"), c.warning))
        }
        ConnectionState::AuthExpired => Some(("Session expired".to_owned(), c.danger)),
    }
}

/// You on the bar, one button that opens your card (`open`): your picture in its ring
/// (`ringed`), your `name` and the `caption`. Not a button in the offline fixture, where
/// there's nothing to press (`works`).
fn you(
    name: &str,
    caption: Caption,
    ringed: Div,
    works: bool,
    open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let Caption {
        shape,
        word,
        text,
        color,
    } = caption;
    // The word a sentence stands in for is still said, and shown on hover, so the status
    // never rests on a shape or a colour alone.
    let said = match word {
        Some(word) => format!("{name}, {word}, {text}. Your profile"),
        None => format!("{name}, {text}. Your profile"),
    };
    let tooltip = word.map(|word| format!("{word} · {text}"));
    let under = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(t.size.caption))
        .text_color(color)
        .children(shape.map(|shape| status::badge(shape, SHAPE, c.panel, t)))
        .child(div().min_w_0().truncate().child(text));
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .truncate()
                .text_size(px(t.size.body))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.to_owned()),
        )
        .child(under);
    div()
        .id("profile-button")
        .role(Role::Button)
        .aria_label(SharedString::from(said))
        .when_some(tooltip, |d, tip| d.tooltip(Tooltip::builder(tip, *t)))
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .p(px(INSET))
        .rounded(px(t.radius.lg))
        .border_1()
        .border_color(gpui::transparent_black())
        .when(works, |d| {
            reachable(d)
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(open)
        })
        .child(ringed)
        .child(words)
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};
    use yapp_client_core::call::YourCamera;
    use yapp_domain::{ProfileColour, Role as WorkspaceRole};

    use super::*;
    use crate::a11y_tree;
    use crate::avatar::Paint;
    use crate::shell_fixture::{Opened, open, workspace};

    fn say(mine: Presence, shown: Status, sentence: Option<&str>) -> (Option<Status>, String) {
        let t = Theme::load(false);
        let caption = caption(&ConnectionState::Online, false, mine, shown, sentence, &t);
        assert_eq!(caption.color, t.colors.soft, "plain text");
        (caption.shape, caption.text)
    }

    #[test]
    fn without_a_sentence_the_bar_says_your_status_as_a_shape_and_a_word() {
        use {Presence as P, Status as S};
        for (mine, shown, word) in [
            (P::Online, S::Online, "Online"),
            (P::Online, S::Idle, "Idle"),
            (P::Idle, S::Idle, "Idle"),
            (P::DoNotDisturb, S::DoNotDisturb, "Do not disturb"),
            (P::Invisible, S::Offline, "Invisible"),
        ] {
            assert_eq!(say(mine, shown, None), (Some(shown), word.to_owned()));
        }
    }

    #[test]
    fn what_youre_up_to_takes_the_words_place_and_a_shape_says_you_arent_online() {
        use {Presence as P, Status as S};
        let up_to = Some("🎨 Painting");
        let painting = "🎨 Painting".to_owned();
        assert_eq!(say(P::Online, S::Online, up_to), (None, painting.clone()));
        assert_eq!(
            say(P::DoNotDisturb, S::DoNotDisturb, up_to),
            (Some(S::DoNotDisturb), painting)
        );
        assert_eq!(
            say(P::Invisible, S::Offline, up_to),
            (Some(S::Offline), "Invisible".to_owned()),
            "no one sees it: the bar says so instead"
        );
    }

    #[test]
    fn a_connection_problem_is_said_before_your_status() {
        let t = Theme::load(true);
        let c = t.colors;
        let say = |connection: ConnectionState, fixture| {
            let (mine, shown) = (Presence::Online, Status::Online);
            let said = caption(&connection, fixture, mine, shown, Some("Focusing"), &t);
            assert_eq!((said.shape, said.word), (None, None));
            (said.text, said.color)
        };
        let offline = ConnectionState::Offline { retry_in_ms: 1500 };
        let retrying = "Offline · retrying in 2 s".to_owned();
        assert_eq!(
            say(ConnectionState::Connecting, false),
            ("Connecting…".into(), c.muted)
        );
        assert_eq!(say(offline, false), (retrying, c.warning));
        assert_eq!(
            say(ConnectionState::AuthExpired, false),
            ("Session expired".into(), c.danger)
        );
        assert_eq!(
            say(ConnectionState::Online, true),
            ("Offline fixture".into(), c.muted)
        );
    }

    /// The app online, on a server with statuses in words, with one voice room.
    fn home(cx: &mut TestAppContext) -> (Opened<'_>, yapp_domain::ChannelId) {
        let mut home = workspace("Home", WorkspaceRole::Member, &["general", "lounge"]);
        home.channels[1].medium = yapp_domain::ChannelMedium::Voice;
        let lounge = home.channels[1].id;
        let mut o = open(cx, vec![home], Vec::new());
        o.shell(|s, _, cx| {
            s.client.pretend_online();
            s.client.pretend_server_has_profile_extras(true);
            s.connection = ConnectionState::Online;
            cx.notify();
        });
        (o, lounge)
    }

    #[gpui::test]
    fn your_face_has_your_colour_on_the_bar_and_in_the_list(cx: &mut TestAppContext) {
        let (mut o, _) = home(cx);
        let (client, channel) = o.shell(|s, _, _| (s.client.clone(), s.channel.expect("open")));
        o.rt.block_on(client.send_message(channel, "hello"))
            .expect("queued");
        // One in 360 people has Rose from their id.
        let me = client.user_id();
        let rose = Some(ProfileColour::Rose);
        let chosen = match Paint::of(me, None) == Paint::of(me, rose) {
            true => Some(ProfileColour::Teal),
            false => rose,
        };
        o.shell(|s, _, cx| {
            s.client.pretend_colour(chosen);
            s.refresh_list();
            cx.notify();
        });
        assert!(o.until(|s| s.list.as_ref().is_some_and(|l| l.len() == 1)));
        o.cx.run_until_parked();
        let faces = |o: &mut Opened<'_>, colour| {
            let fill = Paint::of(me, colour).fill();
            let is = |quad: &&gpui::Quad| quad.background.as_solid() == Some(fill);
            o.cx.update(|window, _| window.painted_quads().iter().filter(is).count())
        };
        assert_eq!(faces(&mut o, None), 0, "the one from your id");
        let yours = faces(&mut o, chosen);
        assert!(yours >= 2, "on the bar and beside the message: {yours}");
    }

    #[gpui::test]
    fn a_press_anywhere_on_you_opens_your_card(cx: &mut TestAppContext) {
        let (mut o, _) = home(cx);
        let bar = o.cx.debug_bounds("user-bar").expect("drawn");
        // On the picture, where the old status menu opened, and on the words.
        for from_left in [18.0, 90.0] {
            let at = gpui::point(bar.left() + px(from_left), bar.center().y);
            o.cx.simulate_click(at, Modifiers::none());
            o.cx.run_until_parked();
            assert!(o.shell(|s, _, _| s.profile_card.is_open()), "{from_left}");
            o.cx.simulate_click(at, Modifiers::none());
            o.cx.run_until_parked();
            assert!(!o.shell(|s, _, _| s.profile_card.is_open()));
        }
    }

    #[gpui::test]
    fn you_are_one_button_that_says_your_status_and_what_youre_up_to(cx: &mut TestAppContext) {
        let (mut o, _) = home(cx);
        o.shell(|s, _, cx| {
            let sentence = StatusTextDto {
                text: "🎨 Painting".into(),
                clear_at: None,
            };
            (s.client).pretend_my_status(Presence::DoNotDisturb, Some(sentence));
            cx.notify();
        });
        let name = o.shell(|s, _, _| s.client.user().display_name.clone());
        let tree = a11y_tree::tree(o.cx);
        let you = tree.labelled(&format!(
            "{name}, Do not disturb, 🎨 Painting. Your profile"
        ));
        assert_eq!(you.role, "Button");
        assert!(tree.children_of(you).iter().all(|n| n.role != "Button"));
    }

    #[gpui::test]
    fn a_connection_lost_only_just_doesnt_show_on_you(cx: &mut TestAppContext) {
        let (mut o, _) = home(cx);
        let name = o.shell(|s, _, _| s.client.user().display_name.clone());
        let says = |o: &mut Opened<'_>, what: &str| {
            a11y_tree::tree(o.cx).labelled(&format!("{name}, {what}. Your profile"));
        };
        says(&mut o, "Online");
        o.shell(|s, _, _| {
            let gone = ConnectionState::Offline { retry_in_ms: 700 };
            s.client.pretend_connection(gone);
        });
        o.cx.run_until_parked();
        says(&mut o, "Online");
        o.cx.executor().advance_clock(crate::connection::SHORT_DROP);
        o.cx.run_until_parked();
        says(&mut o, "Offline · retrying in 1 s");
    }

    #[gpui::test]
    fn the_bar_says_when_your_status_ends(cx: &mut TestAppContext) {
        let (mut o, _) = home(cx);
        let now = OffsetDateTime::now_utc();
        let lunch = StatusTextDto {
            text: "Lunch".into(),
            clear_at: Some(now + time::Duration::hours(1)),
        };
        let line = Sentence::line_of(&lunch, now);
        assert!(line.starts_with("Lunch until "));
        o.shell(|s, _, cx| {
            s.client.pretend_my_status(Presence::Online, Some(lunch));
            cx.notify();
        });
        let name = o.shell(|s, _, _| s.client.user().display_name.clone());
        a11y_tree::tree(o.cx).labelled(&format!("{name}, Online, {line}. Your profile"));
    }

    #[gpui::test]
    fn your_call_stands_over_you_in_the_same_frame(cx: &mut TestAppContext) {
        let (mut o, lounge) = home(cx);
        assert!(o.cx.debug_bounds("voice-bar-buttons").is_none());
        o.shell(|s, _, cx| {
            let me = s.client.user_id();
            let seat = serde_json::json!({ "user_id": me, "channel_id": lounge });
            let seat = serde_json::from_value(seat).expect("a seat");
            (s.client).pretend_in_call(lounge, vec![seat], YourCamera::Off);
            cx.notify();
        });
        let frame = o.cx.debug_bounds("user-bar").expect("drawn");
        let buttons = o.cx.debug_bounds("voice-bar-buttons").expect("in a call");
        assert!(frame.contains(&buttons.origin) && frame.contains(&buttons.bottom_right()));
        let tree = a11y_tree::tree(o.cx);
        let call = tree.labelled("In voice: lounge");
        assert_eq!(call.role, "Region");
        o.tab_to("Leave voice");
        // Your card rises above all of it.
        let you = gpui::point(frame.left() + px(60.0), frame.bottom() - px(20.0));
        o.cx.simulate_click(you, Modifiers::none());
        o.cx.run_until_parked();
        let card = o.cx.debug_bounds("profile-card").expect("opened");
        assert!(card.bottom() < frame.top());
    }
}
