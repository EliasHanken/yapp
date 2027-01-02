//! Settings for safety (M1 slice 9): the people you blocked, and for instance admins,
//! who hit a rate limit lately (spotting abuse, or a limit set too low).

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_domain::UserId;
use yapp_protocol::http::{RateLimitKind, UserDto};

use super::{SettingsPanel, SettingsTab, helper_text};
use crate::avatar;
use crate::errors;
use crate::form;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::list::{Asked, FACE, PeopleKey, Person};
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::note::note;

impl SettingsPanel {
    pub(super) fn load_blocked(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.blocked_people().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let list = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.blocked = list;
                cx.notify();
            });
        }));
    }

    fn unblock(&mut self, user: UserId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.unblock(user).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(Ok(())) => this.load_blocked(cx),
                    Ok(Err(e)) => {
                        this.blocked = Remote::Failed(errors::user_message(&e, "the server"))
                    }
                    Err(e) => this.blocked = Remote::Failed(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn render_blocked_list(
        &self,
        list: &[UserDto],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let rows = (list.iter().enumerate()).map(|(at, user)| {
            let id = user.id;
            let line = SharedString::from(format!("blocked-{id}"));
            let person = Person::new(user);
            let row = (self.blocked_list).row(at, line, person, window, &t, |person| {
                let colour = avatar::chosen_colour(&self.client, id);
                let picture =
                    (user.avatar).and_then(|id| self.blocked_images.ready_picture(id, FACE.px()));
                let label = format!("Unblock {}", self.blocked_list.name_of(user));
                let unblock = SharedString::from(format!("unblock-{id}"));
                let unblock = form::link(unblock, "Unblock", t.colors.accent_text, &t)
                    .aria_label(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.unblock(id, cx)));
                (person.picture(avatar::avatar_in(user, picture, FACE.px(), colour)))
                    .button(unblock)
            });
            row.cursor_default().into_any_element()
        });
        let rows: Vec<_> = rows.collect();
        let hears =
            |this: &mut Self, key: PeopleKey, window: &mut Window, cx: &mut Context<Self>| {
                let asked = this.blocked_list.hears(key, window, cx);
                if let Some(Asked::Press(user, _) | Asked::Menu(user, _)) = asked {
                    this.blocked_list.pick(user, window, cx);
                }
            };
        (self.blocked_list)
            .frame("blocked-people", "Blocked people", window, cx, hears)
            .children(rows)
    }

    /// Before they're drawn: who is blocked now, and their pictures.
    pub(super) fn settle_blocked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blocked_images.set_scale(window.scale_factor());
        let list = self.blocked.loaded().map_or(&[][..], Vec::as_slice);
        let pictures: Vec<_> = list.iter().filter_map(|u| u.avatar).collect();
        let now = list.iter().map(|u| u.id).collect();
        let page = self.frame.page.clone();
        self.blocked_list.tells_apart(list.iter());
        self.blocked_list.show(now, &page, window, cx);
        for id in pictures {
            (self.blocked_images).picture(id, FACE.px(), &self.client, &self.rt, cx, |p| {
                &mut p.blocked_images
            });
        }
    }

    pub(super) fn render_blocked(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let list = match &self.blocked {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(load_failed(
                e.clone(),
                retry_button("blocked-retry", &t).on_click(
                    cx.listener(|this, _, _, cx| this.retry_if_failed(SettingsTab::Blocked, cx)),
                ),
                &t,
            )),
            Remote::Loaded(list) if list.is_empty() => {
                div().child(note("You haven't blocked anyone.", &t))
            }
            Remote::Loaded(list) => div().child(self.render_blocked_list(list, window, cx)),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(helper_text(
                "People you block can't message you one-to-one, and their messages in \
                 channels stay collapsed. In voice they're muted for you, but they can still \
                 hear you. They aren't told.",
                &t,
            ))
            .child(div().text_size(px(t.size.small)).child(list))
    }

    pub(super) fn render_rate_limits(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let list =
            match &self.rate_limits {
                None | Some(Remote::Loading) => div().text_color(c.muted).child("Loading…"),
                Some(Remote::Failed(e)) => div().child(load_failed(
                    e.clone(),
                    retry_button("rate-limits-retry", &t).on_click(cx.listener(
                        |this, _, _, cx| this.retry_if_failed(SettingsTab::RateLimits, cx),
                    )),
                    &t,
                )),
                Some(Remote::Loaded(hits)) if hits.is_empty() => {
                    div().child(note("No one has hit a limit since the server started.", &t))
                }
                Some(Remote::Loaded(hits)) => {
                    div().flex().flex_col().gap(Theme::space(2)).children(
                        hits.iter().enumerate().map(|(ix, h)| {
                            let times = match h.count {
                                1 => "once".to_owned(),
                                n => format!("{n} times"),
                            };
                            let when = self.local_time(h.last_at.unix_timestamp());
                            let what = format!(
                                "{} hit the {} limit {times}",
                                h.user.display_name,
                                limit_name(h.limit)
                            );
                            div()
                                .id(("rate-limit", ix))
                                .role(Role::Note)
                                .aria_label(SharedString::from(format!("{what}, {when}")))
                                .flex()
                                .justify_between()
                                .gap(Theme::space(3))
                                .child(div().flex_1().min_w_0().child(what))
                                .child(
                                    div()
                                        .debug_selector(|| "rate-limit-when".to_owned())
                                        .flex_none()
                                        .text_color(c.muted)
                                        .child(when),
                                )
                        }),
                    )
                }
            };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(helper_text(
                "Who was slowed down lately, newest first. Kept in memory until the server \
                 restarts.",
                &t,
            ))
            .child(div().text_size(px(t.size.small)).child(list))
    }
}

/// A limit's name, as the end of "hit the … limit".
pub fn limit_name(kind: RateLimitKind) -> &'static str {
    match kind {
        RateLimitKind::Messages => "message",
        RateLimitKind::Uploads => "upload",
        RateLimitKind::Presence => "status",
        RateLimitKind::Search => "search",
        RateLimitKind::NewConversations => "new conversation",
        RateLimitKind::Reactions => "reaction",
        RateLimitKind::Votes => "vote",
        RateLimitKind::ForumPosts => "forum post",
        RateLimitKind::Reports => "report",
        RateLimitKind::CrashReports => "crash report",
        RateLimitKind::CallAnswers => "answer about a call",
        RateLimitKind::Export => "export",
        RateLimitKind::Gifs => "GIF search",
        RateLimitKind::Calls => "call",
        RateLimitKind::Voice => "voice change",
        RateLimitKind::VoicePings => "delay report",
        RateLimitKind::CallSignals => "direct call signal",
        RateLimitKind::Interactions => "app use",
        RateLimitKind::SlowMode => "slow mode",
        RateLimitKind::Webhooks => "webhook",
        RateLimitKind::Apps => "app change",
        RateLimitKind::FriendRequests => "friend request",
        RateLimitKind::VoiceHost => "voice hosting",
        RateLimitKind::Rooms => "voice room",
        RateLimitKind::Waves => "wave",
        RateLimitKind::Sounds => "sound in a call",
        RateLimitKind::Roles => "role change",
        RateLimitKind::Asides => "side talk",
        RateLimitKind::Games => "game in a channel",
        RateLimitKind::Rings => "ring in a call",
        RateLimitKind::CallReactions => "reaction in a call",
        RateLimitKind::ServerBusy => "busy server",
        RateLimitKind::Unknown => "other",
    }
}
