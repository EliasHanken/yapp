//! Who is kept out of a channel: by whom, why, until when, and Let back in.

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::channel_bans::ChannelBanDto;

use super::when;
use crate::avatar::ProfileImages;
use crate::blocking::shown_name;
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::running::person_row;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::{follow_within, in_view};
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::waiting::loading;

pub(super) enum KeptOutEvent {
    Dismiss,
    /// Someone was let back in.
    Changed,
}

pub(super) struct KeptOutList {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    images: ProfileImages,
    channel: ChannelId,
    place: String,
    bans: Remote<Vec<ChannelBanDto>>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _task: Option<Task<()>>,
}

impl EventEmitter<KeptOutEvent> for KeptOutList {}

/// Under someone's name: until when, by whom and why.
fn about(ban: &ChannelBanDto) -> String {
    let until = match ban.until {
        Some(until) => format!("Until {}", when(until)),
        None => "Until someone lets them back in".into(),
    };
    let by = (ban.banned_by.as_ref()).map(|by| format!(", by {}", shown_name(by)));
    let why = (!ban.reason.is_empty()).then(|| format!(": {}", ban.reason));
    [Some(until), by, why].into_iter().flatten().collect()
}

impl KeptOutList {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        channel: ChannelId,
        place: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut list = KeptOutList {
            theme,
            rt,
            client,
            images: ProfileImages::default(),
            channel,
            place,
            bans: Remote::Loading,
            error: None,
            busy: false,
            focus,
            scroll: ScrollHandle::default(),
            _task: None,
        };
        list.load(cx);
        list
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (client, channel) = (self.client.clone(), self.channel);
        let job = (self.rt).spawn(async move { client.channel_bans(channel).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let bans = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.bans = bans;
                this.busy = false;
                cx.notify();
            });
        }));
    }

    fn let_back_in(&mut self, user: UserId, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (client, channel) = (self.client.clone(), self.channel);
        let job = (self.rt).spawn(async move { client.let_back_in(channel, user).await });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => cx.emit(KeptOutEvent::Changed),
                    Err(e) => this.error = Some(errors::sentence(&e)),
                }
                this.load(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_rows(&self, bans: &[ChannelBanDto], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let rows = bans.iter().enumerate().map(|(i, ban)| {
            let user = ban.user.id;
            let name = shown_name(&ban.user);
            let status = Some(self.client.status_of(user));
            let row = div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .child(
                    person_row(
                        &ban.user,
                        self.client.is_agent(user),
                        None,
                        status,
                        &self.images,
                        false,
                        &t,
                    )
                    .child(
                        button::secondary_button(("let-back-in", i), "Let back in", &t)
                            .aria_label(format!("Let {name} back in"))
                            .debug_selector(|| format!("let-back-in-{i}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.let_back_in(user, cx);
                            })),
                    ),
                )
                .child(
                    div()
                        .id(("kept-out-about", i))
                        .pl(Theme::space(8))
                        .text_color(t.colors.muted)
                        .child(about(ban)),
                );
            in_view(("kept-out", i), row).into_any_element()
        });
        rows.collect()
    }
}

impl Focusable for KeptOutList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for KeptOutList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = format!("Kept out of {}", self.place).into();
        let quiet = |text: &'static str| {
            div()
                .id("kept-out-says")
                .role(Role::Status)
                .aria_label(text)
                .text_color(c.muted)
                .child(text)
                .into_any_element()
        };
        let body = match &self.bans {
            Remote::Loading => vec![loading("Loading…", &t).into_any_element()],
            Remote::Failed(e) => vec![problem(e.clone(), &t).into_any_element()],
            Remote::Loaded(bans) if bans.is_empty() => vec![quiet(
                "Nobody is kept out. To keep someone out, right-click their name in the channel.",
            )],
            Remote::Loaded(bans) => self.render_rows(bans, cx),
        };
        form::trap_focus(div().id("kept-out"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(440.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                None,
                icon_button("kept-out-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(KeptOutEvent::Dismiss))),
                &t,
            ))
            .when_some(self.error.clone(), |d, e| d.child(problem(e, &t)))
            .child(
                div()
                    .on_children_prepainted(follow_within(&self.scroll))
                    .id("kept-out-list")
                    .debug_selector(|| "kept-out-list".into())
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .max_h(px(360.0))
                    // The scrollbar is beside the buttons.
                    .mr(-Theme::space(4))
                    .pr(Theme::space(4))
                    .children(body)
                    .scrolls_with(&self.scroll, &t),
            )
    }
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;
    use yapp_protocol::http::UserDto;

    use super::*;
    use crate::shell::{ModalKind, Shell};

    impl Shell {
        /// `people` are kept out, in the list of them if it's open, as if the server had
        /// said so.
        pub(crate) fn pretend_kept_out(&mut self, people: Vec<UserDto>, cx: &mut Context<Self>) {
            let ban = |user| ChannelBanDto {
                user,
                banned_by: None,
                reason: "spam".into(),
                at: OffsetDateTime::UNIX_EPOCH,
                until: None,
            };
            if let Some(list) = self.modal_view::<KeptOutList>(ModalKind::KeptOut) {
                list.update(cx, |list, cx| {
                    list.bans = Remote::Loaded(people.into_iter().map(ban).collect());
                    list.error = None;
                    cx.notify();
                });
            }
        }
    }

    #[test]
    fn a_row_says_until_when_by_whom_and_why() {
        let person = |name: &str| UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        };
        let now = OffsetDateTime::now_utc();
        let mut ban = ChannelBanDto {
            user: person("Bob"),
            banned_by: Some(person("Mira")),
            reason: "spam".into(),
            at: now,
            until: None,
        };
        assert_eq!(
            about(&ban),
            "Until someone lets them back in, by Mira: spam"
        );
        ban.until = Some(now + time::Duration::days(1));
        (ban.banned_by, ban.reason) = (None, String::new());
        assert!(about(&ban).starts_with("Until tomorrow "));
    }
}
