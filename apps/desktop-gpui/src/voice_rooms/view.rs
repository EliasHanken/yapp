//! How the page looks: what a bot in a room can do, then a switch for each room. Everything
//! in it wraps, for a narrow window. What it's drawn in scrolls, and follows the keys.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};

use time::OffsetDateTime;

use super::{Here, Room, VoiceRooms, words};
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::settings::{choice_card, helper_text};
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::in_view::in_view;
use crate::ui::load_failed::retry_button;
use crate::ui::pill::bot_tag;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;
use crate::ui::switch::switch_row;
use crate::ui::waiting::loading;

impl Render for VoiceRooms {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.hand_keys(window, cx);
        let t = self.theme;
        let body: Vec<AnyElement> = match &self.here {
            Remote::Loading => vec![loading("Loading…", &t).small().into_any_element()],
            Remote::Failed(why) => vec![
                problem(why.clone(), &t).into_any_element(),
                in_view(
                    "voice-rooms-retry-part",
                    div().flex().child(
                        retry_button("voice-rooms-retry", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.try_again(cx))),
                    ),
                )
                .into_any_element(),
            ],
            Remote::Loaded(here) => self.render_rooms(here, cx),
        };
        div()
            .id("voice-rooms")
            .role(Role::Group)
            .aria_label(SharedString::from(self.title()))
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .text_size(px(t.size.small))
            .children(self.here.loaded().map(|here| self.render_app(here)))
            .child(self.render_what_it_can())
            .children(self.render_holder_gone(cx))
            .children(self.timed_out().map(|until| {
                let end = crate::status_sentence::until::end(until, OffsetDateTime::now_utc());
                helper_text(words::timed_out(&end), &t).text_color(t.colors.text)
            }))
            .children(self.problem.clone().map(|why| problem(why, &t)))
            .children(body)
    }
}

impl VoiceRooms {
    /// Which app it is.
    fn render_app(&self, here: &Here) -> Div {
        let t = self.theme;
        let bot = &here.app.bot;
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.name.clone()),
            )
            .child(bot_tag(here.app.official, &t))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.colors.muted)
                    .child(format!("@{}", bot.username)),
            )
    }

    /// What the bot can do and learn in a room, before anyone turns one on.
    fn render_what_it_can(&self) -> Div {
        let t = self.theme;
        let c = t.colors;
        let line = |glyph: Icon, ink, says: &'static str| {
            div()
                .flex()
                .items_start()
                .gap(Theme::space(2))
                .child(div().flex_none().pt(px(1.0)).child(icon(glyph, 14.0, ink)))
                .child(helper_text(says, &t).flex_1().min_w_0().text_color(c.soft))
        };
        choice_card(&t)
            .child(line(
                Icon::Check,
                c.success,
                "It can play sound in the rooms you turn on. Each person chooses to listen.",
            ))
            .child(line(
                Icon::Show,
                c.muted,
                "It can see who's in the room and when they talk.",
            ))
            .child(line(Icon::Muted, c.muted, "It can't hear anybody."))
    }

    /// Whoever holds its token is gone: who, that they can still use it, and the way to a new one.
    fn render_holder_gone(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let t = self.theme;
        let here = self.here.loaded()?;
        let says = words::holder_gone(&self.name, here.holder_gone.as_ref()?);
        let button = self.timed_out().is_none().then(|| {
            let button = secondary_button("voice-rooms-new-token", "New token…", &t)
                .aria_label(SharedString::from(words::new_token(&self.name)))
                .on_click(cx.listener(|this, _, _, cx| this.want_new_token(cx)));
            in_view("voice-rooms-new-token-part", div().flex().child(button))
        });
        let card = choice_card(&t)
            .id("voice-rooms-holder")
            .role(Role::Group)
            .aria_label("Its token")
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(Theme::space(2))
                    .child((div().flex_none().pt(px(1.0))).child(icon(
                        Icon::Failed,
                        14.0,
                        t.colors.warning,
                    )))
                    .child(
                        helper_text(says, &t)
                            .flex_1()
                            .min_w_0()
                            .text_color(t.colors.text),
                    ),
            )
            .children(button);
        Some(card)
    }

    fn render_rooms(&self, here: &Here, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        if here.rooms.is_empty() {
            let none = "There are no voice rooms here that you can see.";
            return vec![helper_text(none, &t).into_any_element()];
        }
        let app = &here.app;
        let off = (!app.enabled || app.killed || app.paused).then(|| {
            let says = format!("{} is switched off, so it plays nowhere now.", self.name);
            helper_text(says, &t).into_any_element()
        });
        let rooms: Vec<_> = (here.rooms.iter())
            .map(|room| self.render_room(room, &app.scopes, cx))
            .collect();
        let rooms = choice_card(&t)
            .id("voice-rooms-where")
            .role(Role::Group)
            .aria_label("Where it may play")
            .p(Theme::space(1))
            .gap(px(2.0))
            .children(rooms);
        let after = format!("Turn a room off and {} is out of it at once.", self.name);
        (off.into_iter())
            .chain([
                section_label("Where it may play", &t).into_any_element(),
                rooms.into_any_element(),
                helper_text(after, &t).into_any_element(),
            ])
            .collect()
    }

    /// Its switch, and under it whether to let the bot in where it has to be.
    fn render_room(&self, room: &Room, scopes: &[String], cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let id = room.id;
        let (on, may) = (self.is_on(room), self.timed_out().is_none());
        let outside = room.is_without_it() && may;
        let glyph = match room.private {
            true => Icon::PrivateChannel,
            false => Icon::Voice,
        };
        let detail = words::about(room, on, &self.name);
        let named = room.name.clone();
        let switch = switch_row(
            SharedString::from(format!("voice-room-{id}")),
            icon(glyph, 16.0, t.colors.muted),
            room.name.clone(),
            Some(detail.into()),
            on,
            may,
            &t,
        )
        .debug_selector(move || format!("voice-room-{named}"))
        .when_some(self.switches.get(&id), |d, keys| d.track_focus(keys))
        .map(|d| match may {
            true => d.on_click(cx.listener(move |this, _, _, cx| this.press(id, cx))),
            // The keys still go through the rooms, to hear how each stands.
            false => reachable(d).focus_visible(|s| s.bg(t.colors.hover)),
        });
        let asked = outside && self.asking == Some(id);
        // On already, by someone who didn't let it in: there's nothing to turn on for that.
        let offer = (outside && on && !asked).then(|| {
            let label = format!("Let {} in…", self.name);
            let button = secondary_button(
                SharedString::from(format!("voice-room-offer-{id}")),
                label,
                &t,
            )
            .aria_label(SharedString::from(format!(
                "Let {} into {}…",
                self.name, room.name
            )))
            .on_click(cx.listener(move |this, _, _, cx| this.ask(id, cx)));
            let part = SharedString::from(format!("voice-room-offer-part-{id}"));
            in_view(part, div().flex().px(Theme::space(2)).child(button))
        });
        let question = asked.then(|| {
            let part = SharedString::from(format!("voice-room-asks-part-{id}"));
            in_view(part, self.render_question(room, on, scopes, cx))
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(in_view(
                SharedString::from(format!("voice-room-part-{id}")),
                switch,
            ))
            .children(offer)
            .children(question)
    }

    /// "Let Music into Planning?", with all that this gives it.
    fn render_question(
        &self,
        room: &Room,
        on: bool,
        scopes: &[String],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let title = SharedString::from(format!("Let {} into {}?", self.name, room.name));
        let yes = match (self.letting_in, on) {
            (true, _) => "Letting it in…",
            (false, true) => "Let it in",
            (false, false) => "Let it in and turn on",
        };
        choice_card(&t)
            .id("voice-rooms-question")
            .role(Role::Group)
            .aria_label(title.clone())
            .mx(Theme::space(2))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(helper_text(words::lets_it(&self.name, scopes, room), &t))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(Theme::space(2))
                    .child(
                        primary_button("voice-rooms-let-in", yes, !self.letting_in, &t)
                            .track_focus(&self.let_in_button)
                            .on_click(cx.listener(|this, _, _, cx| this.let_it_in(cx))),
                    )
                    .child(
                        secondary_button("voice-rooms-not-now", "Not now", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.not_now(cx))),
                    ),
            )
    }
}
