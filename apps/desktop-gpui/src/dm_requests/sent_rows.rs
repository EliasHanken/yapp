//! The Requests page's **Sent**: the friend requests you sent, each with Cancel.
//!
//! One shows only that it went: whether it reached them is theirs
//! (docs/plans/2026-12-20-friends.md, "Finding someone by username").

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::ClientError;
use yapp_domain::FriendRequestId;
use yapp_protocol::friends::OutgoingFriendRequestDto;

use super::page::{PICTURE, RequestsPage};
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::button;

/// Whom `request` is to: someone you can't otherwise see only as the name you typed.
fn to(request: &OutgoingFriendRequestDto) -> String {
    match &request.user {
        Some(user) => shown_name(user).to_owned(),
        None => format!("@{}", request.username),
    }
}

impl RequestsPage {
    /// Cancel the friend request `id`, sent to `to`.
    fn cancel_sent(
        &mut self,
        id: FriendRequestId,
        to: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        self.cancelling = Some(id);
        self.error = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.cancel_friend_request(id).await });
        // It's told how that went even if it's been left meanwhile.
        let page = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let done = match job.await {
                Ok(done) => done,
                Err(e) => Err(ClientError::Network(e.to_string())),
            };
            let _ = page.update_in(cx, |page, window, cx| page.cancelled(&to, done, window, cx));
        })
        .detach();
        cx.notify();
    }

    /// The request to `to` is cancelled, or why not. Its row is gone then, and the button
    /// that had the keys with it: the page takes them.
    pub(super) fn cancelled(
        &mut self,
        to: &str,
        done: Result<(), ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancelling = None;
        match done {
            Err(e) => {
                let why = crate::friends::why(&e, &self.client);
                self.failed(format!("Couldn't cancel your request to {to}: {why}"), cx);
            }
            Ok(()) => {
                self.refresh(cx);
                if self.focus.contains_focused(window, cx) {
                    window.focus(&self.focus, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn render_sent(
        &self,
        ix: usize,
        r: &OutgoingFriendRequestDto,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let (id, to) = (r.id, to(r));
        let sent = (r.sent_at.unix_timestamp_nanos() / 1_000_000) as i64;
        let key = SharedString::from(format!("friend-cancel-{id}"));
        let cancel = button::secondary_button(key, "Cancel", &t)
            .aria_label(SharedString::from(format!("Cancel your request to {to}")))
            .debug_selector(move || format!("friend-cancel-{ix}"))
            .on_click({
                let to = to.clone();
                cx.listener(move |this, _, window, cx| this.cancel_sent(id, to.clone(), window, cx))
            });
        let picture = match &r.user {
            Some(user) => self.picture(user),
            None => div()
                .size(px(PICTURE))
                .rounded_full()
                .bg(c.hover)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::Pending, 14.0, c.muted))
                .into_any_element(),
        };
        let label = format!("Request to {to}, sent {}", ago_spoken(sent, now, &self.tz));
        let detail = match &r.user {
            Some(_) => format!("@{} · sent {}", r.username, ago(sent, now, &self.tz)),
            None => format!("Sent {}", ago(sent, now, &self.tz)),
        };
        div()
            .id(SharedString::from(format!("sent-{id}")))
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
            .child(div().flex_none().child(picture))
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
                            .child(to),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(c.muted)
                            .child(detail),
                    ),
            )
            .child(div().flex_none().child(cancel))
            .into_any_element()
    }
}
