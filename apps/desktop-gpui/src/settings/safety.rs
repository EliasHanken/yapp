//! Settings for safety (M1 slice 9): the people you blocked, and for instance admins,
//! who hit a rate limit lately (spotting abuse, or a limit set too low).

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use yapp_domain::UserId;
use yapp_protocol::http::RateLimitKind;

use super::{SettingsPanel, SettingsTab};
use crate::errors;
use crate::form;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::load_failed::{load_failed, retry_button};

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

    pub(super) fn render_blocked(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let list =
            match &self.blocked {
                Remote::Loading => div().text_color(c.muted).child("Loading…"),
                Remote::Failed(e) => {
                    div().child(load_failed(
                        e.clone(),
                        retry_button("blocked-retry", &t).on_click(cx.listener(
                            |this, _, _, cx| this.retry_if_failed(SettingsTab::Blocked, cx),
                        )),
                        &t,
                    ))
                }
                Remote::Loaded(list) if list.is_empty() => div()
                    .text_color(c.muted)
                    .child("You haven't blocked anyone."),
                Remote::Loaded(list) => div().flex().flex_col().gap(Theme::space(2)).children(
                    list.iter().enumerate().map(|(i, u)| {
                        let id = u.id;
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .gap(Theme::space(2))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(u.display_name.clone()),
                                    )
                                    .child(
                                        div().text_color(c.muted).child(format!("@{}", u.username)),
                                    ),
                            )
                            .child(
                                form::link(("unblock", i), "Unblock", c.accent_text, &t)
                                    .focusable()
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.unblock(id, cx)),
                                    ),
                            )
                    }),
                ),
            };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(div().text_size(px(t.size.small)).text_color(c.muted).child(
                "People you block can't message you one-to-one, and their messages in \
                 channels stay collapsed. In voice they're muted for you, but they can still \
                 hear you. They aren't told.",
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
                Some(Remote::Loaded(hits)) if hits.is_empty() => div()
                    .text_color(c.muted)
                    .child("No one has hit a limit since the server started."),
                Some(Remote::Loaded(hits)) => div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(hits.iter().map(|h| {
                        let times = match h.count {
                            1 => "once".to_owned(),
                            n => format!("{n} times"),
                        };
                        let when = self.local_time(h.last_at.unix_timestamp());
                        div()
                            .flex()
                            .justify_between()
                            .gap(Theme::space(3))
                            .child(div().flex_1().child(format!(
                                "{} hit the {} limit {times}",
                                h.user.display_name,
                                limit_name(h.limit)
                            )))
                            .child(div().flex_none().text_color(c.muted).child(when))
                    })),
            };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(div().text_size(px(t.size.small)).text_color(c.muted).child(
                "Who was slowed down lately, newest first. Kept in memory until the server \
                 restarts.",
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
        RateLimitKind::CallReactions => "reaction in a call",
        RateLimitKind::ServerBusy => "busy server",
        RateLimitKind::Unknown => "other",
    }
}
