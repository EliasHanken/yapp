//! The Requests page's **Friend requests** (Friends slice 4): everyone who asked to be
//! your friend and waits on you, newest first, each with Accept, Decline and a ⋯ menu
//! with Block (asks first) and Report… (the report sheet; reporting declines it too).
//! None of it tells the sender anything: to them a request stays "sent".

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use yapp_client_core::ClientError;
use yapp_protocol::friends::IncomingFriendRequestDto;
use yapp_protocol::http::UserDto;

use super::page::{RequestsEvent, RequestsPage};
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::friends::FriendAction;
use crate::icons::Icon;
use crate::report_sheet::ReportSubject;
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::button;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{Menu, MenuEvent, MenuItem};

/// What can be done with a friend request waiting on you.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FriendAnswer {
    Accept,
    Decline,
    /// From its ⋯ menu: blocks the one who asked (which takes their request away).
    Block,
}

impl FriendAnswer {
    /// The same as everywhere else a request is answered.
    fn action(self) -> Option<FriendAction> {
        match self {
            FriendAnswer::Accept => Some(FriendAction::Accept),
            FriendAnswer::Decline => Some(FriendAction::Decline),
            FriendAnswer::Block => None,
        }
    }

    /// What didn't happen, before the reason.
    fn failed(self, name: &str) -> String {
        match self.action() {
            Some(action) => action.failed(name),
            None => format!("Couldn't block {name}"),
        }
    }
}

/// What a friend request's ⋯ menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FriendMore {
    Block,
    Report,
}

/// What its ⋯ menu offers: Block, and Report… where the server takes reports.
pub(crate) fn more_actions(reports: bool) -> Vec<FriendMore> {
    let mut more = vec![FriendMore::Block];
    if reports {
        more.push(FriendMore::Report);
    }
    more
}

impl RequestsPage {
    /// Answer `from`'s friend request. Block asks first.
    pub(super) fn answer_friend(
        &mut self,
        from: UserDto,
        answer: FriendAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        if answer == FriendAnswer::Block {
            // The question gives the keys back to whoever had them as it opened: the
            // page, at least, never nowhere (a ⋯ menu opened by pointer may have left
            // none), so the keys are on the page again after it.
            if !self.focus.contains_focused(window, cx) {
                window.focus(&self.focus, cx);
            }
            let ask = asks::block(shown_name(&from));
            let yes = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
                this.send_friend_answer(from.clone(), FriendAnswer::Block, window, cx)
            });
            cx.emit(RequestsEvent::Confirm(yes));
            return;
        }
        self.send_friend_answer(from, answer, window, cx);
    }

    /// Tell the server. Each call reads the friend lists again before it returns, so
    /// the answered request is gone when it does. Another answer still on its way
    /// (a Block confirmed after Accept was pressed elsewhere) sends nothing and says so.
    fn send_friend_answer(
        &mut self,
        from: UserDto,
        answer: FriendAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            self.error = Some(format!(
                "{}: another answer is still on its way. Try again in a moment.",
                answer.failed(shown_name(&from))
            ));
            cx.notify();
            return;
        }
        self.friend_answering = Some((from.id, answer));
        self.error = None;
        let id = from.id;
        let job = match answer.action() {
            Some(action) => {
                let answered = action.run(&self.client, id);
                (self.rt).spawn(async move { answered.await.map(|_| ()) })
            }
            None => {
                let client = self.client.clone();
                self.rt.spawn(async move { client.block(id).await })
            }
        };
        // It's told how that went even if it's been left meanwhile.
        let page = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let done = match job.await {
                Ok(done) => done,
                Err(e) => Err(ClientError::Network(e.to_string())),
            };
            let _ = page.update_in(cx, |page, window, cx| {
                page.friend_answered(&from, answer, done, window, cx)
            });
        })
        .detach();
        cx.notify();
    }

    /// `answer` to `from` came back. Done, its row is gone, and the button that had the
    /// keys with it: the page takes them.
    pub(super) fn friend_answered(
        &mut self,
        from: &UserDto,
        answer: FriendAnswer,
        done: Result<(), ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.friend_answering = None;
        match done {
            Err(e) => {
                let why = crate::friends::why(&e, &self.client);
                self.failed(format!("{}: {why}", answer.failed(shown_name(from))), cx);
            }
            Ok(()) => {
                if let Some(action) = answer.action() {
                    cx.emit(RequestsEvent::Answered(from.clone(), action));
                }
                self.refresh(cx);
                if self.focus.contains_focused(window, cx) {
                    window.focus(&self.focus, cx);
                }
            }
        }
        cx.notify();
    }

    /// The ⋯ button on `from`'s request: open its menu under it, or close it.
    fn friend_more_clicked(
        &mut self,
        from: &UserDto,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.friend_menu
            .button_clicked(from.clone(), click, window, cx);
        cx.notify();
    }

    pub(super) fn friend_more_chose(
        &mut self,
        event: MenuEvent<FriendMore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.friend_menu.close(window, cx);
        cx.notify();
        let (MenuEvent::Chose(more), Some(from)) = (event, from) else {
            return;
        };
        match more {
            FriendMore::Block => self.answer_friend(from, FriendAnswer::Block, window, cx),
            FriendMore::Report => cx.emit(RequestsEvent::Report(ReportSubject::FriendRequest {
                user: from.id,
                name: shown_name(&from).to_owned(),
            })),
        }
    }

    /// `from`'s ⋯ menu, if it's open.
    fn render_friend_menu(&self, from: &UserDto, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.friend_menu.target().filter(|u| u.id == from.id)?;
        let reports = self.client.server_has_moderation();
        let menu = more_actions(reports).into_iter().fold(
            Menu::new("friend-request-menu", shown_name(from).to_owned()),
            |menu, more| {
                let item = match more {
                    FriendMore::Block => MenuItem::new(more, "Block").icon(Icon::Block).danger(),
                    FriendMore::Report => MenuItem::new(more, "Report…").icon(Icon::Report),
                };
                menu.item(item)
            },
        );
        self.friend_menu.render(
            menu,
            |this: &mut Self| &mut this.friend_menu,
            |this, event, window, cx| this.friend_more_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }

    /// One friend request: who, when they asked, and Accept · Decline · ⋯.
    pub(super) fn render_friend_request(
        &self,
        ix: usize,
        r: &IncomingFriendRequestDto,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let user = &r.user;
        let name = shown_name(user).to_owned();
        let sent = (r.sent_at.unix_timestamp_nanos() / 1_000_000) as i64;
        let waiting = self.busy();
        // Its own, so the keys never end up on another request's.
        let id = |what: &str| SharedString::from(format!("friend-request-{what}-{}", user.id));
        let accept = {
            let from = user.clone();
            button::primary_button(id("accept"), "Accept", !waiting, &t)
                .aria_label(SharedString::from(FriendAction::Accept.spoken(&name)))
                .debug_selector(move || format!("friend-request-accept-{ix}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.answer_friend(from.clone(), FriendAnswer::Accept, window, cx)
                }))
        };
        let decline = {
            let from = user.clone();
            button::secondary_button(id("decline"), "Decline", &t)
                .aria_label(SharedString::from(FriendAction::Decline.spoken(&name)))
                .debug_selector(move || format!("friend-request-decline-{ix}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.answer_friend(from.clone(), FriendAnswer::Decline, window, cx)
                }))
        };
        let more = {
            let from = user.clone();
            div()
                .relative()
                .flex_none()
                .child(
                    IconButton::new(id("more"), Icon::More, format!("More for {name}'s request"))
                        .build(&t)
                        .debug_selector(move || format!("friend-request-more-{ix}"))
                        .on_click(cx.listener(move |this, click, window, cx| {
                            this.friend_more_clicked(&from, click, window, cx)
                        })),
                )
                .children(self.render_friend_menu(user, cx))
        };
        let label = format!(
            "{name} (@{}) asked to be friends, {}",
            user.username,
            ago_spoken(sent, now, &self.tz)
        );
        div()
            .id(id("row"))
            .role(Role::ListItem)
            .aria_label(SharedString::from(label))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .p(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .child(div().flex_none().child(self.picture(user)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(c.muted)
                            .child(format!(
                                "@{} · wants to be friends · {}",
                                user.username,
                                ago(sent, now, &self.tz)
                            )),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(accept)
                    .child(decline)
                    .child(more),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_is_offered_only_where_the_server_takes_reports() {
        assert_eq!(more_actions(true), [FriendMore::Block, FriendMore::Report]);
        assert_eq!(more_actions(false), [FriendMore::Block]);
    }
}
