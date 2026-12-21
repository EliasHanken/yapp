//! The Friends page, in the main area: the friend requests waiting on you (Accept ·
//! Decline), your friends online and then the rest (each with Message and Remove), and
//! the requests you sent (Cancel). Sections, not tabs: one calm list, read top to
//! bottom, with only the sections that have someone in them.
//!
//! A request you sent shows only that it went: whether it reached them is theirs
//! (docs/plans/2026-12-20-friends.md, "Finding someone by username").

use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{FriendRequestId, UserId};
use yapp_protocol::friends::{FriendsResponse, IncomingFriendRequestDto, OutgoingFriendRequestDto};
use yapp_protocol::http::UserDto;

use super::{by_name, is_online};
use crate::avatar::{self, ProfileImages};
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::icons::{Icon, icon};
use crate::message_list::now_ms;
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::avatar::AvatarSize;
use crate::ui::button;
use crate::ui::empty_state::empty_state;
use crate::ui::icon_button::icon_button;
use crate::ui::section_label::section_label;

/// A picture on the page, in points.
const PICTURE: f32 = AvatarSize::Message.px();

/// What the page tells the shell.
pub(crate) enum FriendsEvent {
    /// Open (or start) your conversation with this friend.
    Message(UserId),
    /// Open the Add friend dialog.
    AddFriend,
    /// Ask this before doing it (removing a friend).
    Confirm(Confirmation),
}

impl EventEmitter<FriendsEvent> for FriendsPage {}

/// What the page asks client-core to do, and to whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Accept(UserDto),
    Decline(UserDto),
    Cancel { id: FriendRequestId, to: String },
    Remove(UserDto),
}

impl Action {
    /// What didn't happen, before the reason.
    fn failed(&self) -> String {
        match self {
            Action::Accept(u) => format!("Couldn't accept {}'s request", shown_name(u)),
            Action::Decline(u) => format!("Couldn't decline {}'s request", shown_name(u)),
            Action::Cancel { to, .. } => format!("Couldn't cancel your request to {to}"),
            Action::Remove(u) => format!("Couldn't remove {} as a friend", shown_name(u)),
        }
    }
}

pub struct FriendsPage {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    tz: TimeZone,
    /// As the shell last passed them on from client-core.
    pub(super) lists: FriendsResponse,
    /// The action on its way: the page's buttons wait for it.
    pub(super) acting: Option<Action>,
    /// Why the last action didn't go through.
    pub(super) error: Option<String>,
    images: ProfileImages,
    focus: FocusHandle,
    task: Option<Task<()>>,
    /// Statuses to show instead of client-core's, which an offline client can't be told.
    #[cfg(test)]
    pub(super) statuses: std::collections::HashMap<UserId, yapp_domain::Status>,
}

impl FriendsPage {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        lists: FriendsResponse,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = FriendsPage {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            lists: super::no_lists(),
            acting: None,
            error: None,
            images: ProfileImages::default(),
            focus: cx.focus_handle(),
            task: None,
            #[cfg(test)]
            statuses: Default::default(),
        };
        page.set_lists(lists, cx);
        page
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Show `lists`, as client-core now holds them.
    pub fn set_lists(&mut self, lists: FriendsResponse, cx: &mut Context<Self>) {
        self.lists = lists;
        self.fetch_pictures(cx);
        cx.notify();
    }

    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let ids: std::collections::HashSet<_> = self
            .lists
            .friends
            .iter()
            .map(|f| &f.user)
            .chain(self.lists.incoming.iter().map(|r| &r.user))
            .chain(self.lists.outgoing.iter().filter_map(|r| r.user.as_ref()))
            .filter_map(|u| u.avatar)
            .collect();
        for id in ids {
            self.images
                .picture(id, PICTURE, &self.client, &self.rt, cx, |p| &mut p.images);
        }
    }

    /// What `user` shows as.
    fn status_of(&self, user: UserId) -> yapp_domain::Status {
        #[cfg(test)]
        if let Some(status) = self.statuses.get(&user) {
            return *status;
        }
        self.client.status_of(user)
    }

    /// Do `action`; removing a friend asks first.
    pub(super) fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.acting.is_some() {
            return;
        }
        if let Action::Remove(user) = &action {
            let ask = asks::remove_friend(shown_name(user));
            let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
                this.send(action.clone(), window, cx)
            });
            cx.emit(FriendsEvent::Confirm(confirmation));
            return;
        }
        self.send(action, window, cx);
    }

    /// Ask client-core to do `action`. Each call reads the lists again before it
    /// returns, so the page shows the change at once.
    fn send(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.acting.is_some() {
            return;
        }
        self.acting = Some(action.clone());
        self.error = None;
        let client = self.client.clone();
        let call = action.clone();
        let job = self.rt.spawn(async move {
            match call {
                Action::Accept(u) => client.accept_friend_request(u.id).await,
                Action::Decline(u) => client.decline_friend_request(u.id).await,
                Action::Cancel { id, .. } => client.cancel_friend_request(id).await,
                Action::Remove(u) => client.remove_friend(u.id).await,
            }
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let done = match job.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(ClientError::Network(e.to_string())),
            };
            let _ = this.update_in(cx, |this, window, cx| this.done(&action, done, window, cx));
        }));
        cx.notify();
    }

    /// `action` came back. Done, its row is gone or has moved, and the button that had
    /// the keys with it: the page takes them, so Tab goes on from its first button.
    pub(super) fn done(
        &mut self,
        action: &Action,
        result: Result<(), ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.acting = None;
        match result {
            Err(e) => {
                let why = super::why(&e, &self.client);
                self.error = Some(format!("{}: {why}", action.failed()));
            }
            Ok(()) => {
                let lists = self.client.friend_lists();
                self.set_lists(lists, cx);
                if self.focus.contains_focused(window, cx) {
                    window.focus(&self.focus, cx);
                }
            }
        }
        cx.notify();
    }

    fn picture(&self, user: &UserDto, with_status: bool) -> AnyElement {
        let ready = user
            .avatar
            .and_then(|id| self.images.ready_picture(id, PICTURE));
        let picture = avatar::avatar(user, ready, PICTURE);
        match with_status {
            true => crate::status::with_status(
                picture,
                PICTURE,
                self.status_of(user.id),
                self.theme.colors.bg,
                &self.theme,
            ),
            false => picture,
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        div()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .justify_between()
            .gap(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .child(
                div()
                    .id("friends-title")
                    .role(Role::Heading)
                    .aria_label("Friends")
                    .font_weight(FontWeight::MEDIUM)
                    .child("Friends"),
            )
            .child(
                button::primary_button("friends-add", "Add friend", true, &t)
                    .debug_selector(|| "friends-add".to_owned())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FriendsEvent::AddFriend))),
            )
    }

    /// Offline, the lists are the ones kept from the last connection: say so, calmly.
    fn render_offline(&self) -> Option<impl IntoElement + use<>> {
        if self.client.connection() == ConnectionState::Online {
            return None;
        }
        let t = self.theme;
        let words = "You're offline. This is your list from when you were last connected.";
        Some(
            div()
                .id("friends-offline")
                .role(Role::Status)
                .aria_label(words)
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(4))
                .py(Theme::space(2))
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(icon(Icon::Offline, 12.0, t.colors.muted))
                .child(words),
        )
    }

    fn render_error(&self) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        self.error.clone().map(|e| {
            div()
                .id("friends-error")
                .role(Role::Alert)
                .aria_label(SharedString::from(e.clone()))
                .flex_none()
                .px(Theme::space(4))
                .py(Theme::space(2))
                .text_size(px(t.size.small))
                .text_color(t.colors.danger)
                .child(e)
        })
    }

    /// One person's line: picture, name, a quieter second line, and buttons at the end.
    fn person_row(
        &self,
        key: SharedString,
        label: String,
        picture: AnyElement,
        name: String,
        detail: String,
        buttons: Vec<Stateful<Div>>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        div()
            .id(key)
            .role(Role::ListItem)
            .aria_label(SharedString::from(label))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .hover(|s| s.bg(c.hover))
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
                            .child(name),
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
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .children(buttons),
            )
    }

    /// A section's heading ("Online · 3") and its rows; `id` names it for a screen
    /// reader.
    fn section(&self, id: &'static str, title: &str, rows: Vec<AnyElement>) -> AnyElement {
        let t = self.theme;
        div()
            .id(id)
            .role(Role::List)
            .aria_label(SharedString::from(title.to_owned()))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                section_label(title.to_owned(), &t)
                    .px(Theme::space(3))
                    .py(px(4.0)),
            )
            .children(rows)
            .into_any_element()
    }

    fn render_incoming(
        &self,
        ix: usize,
        r: &IncomingFriendRequestDto,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let user = &r.user;
        let name = shown_name(user).to_owned();
        let sent = ms(r.sent_at);
        let waiting = self.acting.is_some();
        let accept = {
            let action = Action::Accept(user.clone());
            button::primary_button(("friend-accept", ix), "Accept", !waiting, &t)
                .aria_label(SharedString::from(format!(
                    "Accept {name}'s friend request"
                )))
                .debug_selector(move || format!("friend-accept-{ix}"))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.act(action.clone(), window, cx)),
                )
        };
        let decline = {
            let action = Action::Decline(user.clone());
            button::secondary_button(("friend-decline", ix), "Decline", &t)
                .aria_label(SharedString::from(format!(
                    "Decline {name}'s friend request"
                )))
                .debug_selector(move || format!("friend-decline-{ix}"))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.act(action.clone(), window, cx)),
                )
        };
        let label = format!(
            "{name} (@{}) asked to be friends, {}",
            user.username,
            ago_spoken(sent, now, &self.tz)
        );
        let detail = format!("@{} · asked {}", user.username, ago(sent, now, &self.tz));
        self.person_row(
            format!("incoming-{ix}").into(),
            label,
            self.picture(user, false),
            name,
            detail,
            vec![accept, decline],
        )
        .into_any_element()
    }

    fn render_friend(&self, ix: usize, user: &UserDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let name = shown_name(user).to_owned();
        let status = self.status_of(user.id);
        let sentence = self.client.status_text_of(user.id).map(|s| s.text);
        let detail = crate::status_sentence::shown(sentence.as_deref(), status);
        let id = user.id;
        let message = button::secondary_button(("friend-message", ix), "Message", &t)
            .aria_label(SharedString::from(format!("Message {name}")))
            .debug_selector(move || format!("friend-message-{ix}"))
            .on_click(cx.listener(move |_, _, _, cx| {
                // Not also a click on the row around it.
                cx.stop_propagation();
                cx.emit(FriendsEvent::Message(id))
            }));
        let remove = {
            let action = Action::Remove(user.clone());
            icon_button(
                ("friend-remove", ix),
                Icon::RemovePerson,
                "Remove friend",
                &t,
            )
            .aria_label(SharedString::from(format!("Remove {name} as a friend")))
            .debug_selector(move || format!("friend-remove-{ix}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.act(action.clone(), window, cx)
            }))
        };
        let label = format!("{name} (@{}), {detail}", user.username);
        self.person_row(
            format!("page-friend-{ix}").into(),
            label,
            self.picture(user, true),
            name,
            detail,
            vec![message, remove],
        )
        .cursor_pointer()
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(FriendsEvent::Message(id))))
        .into_any_element()
    }

    fn render_outgoing(
        &self,
        ix: usize,
        r: &OutgoingFriendRequestDto,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let to = match &r.user {
            Some(user) => shown_name(user).to_owned(),
            None => format!("@{}", r.username),
        };
        let sent = ms(r.sent_at);
        let cancel = {
            let action = Action::Cancel {
                id: r.id,
                to: to.clone(),
            };
            button::secondary_button(("friend-cancel", ix), "Cancel", &t)
                .aria_label(SharedString::from(format!("Cancel your request to {to}")))
                .debug_selector(move || format!("friend-cancel-{ix}"))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.act(action.clone(), window, cx)),
                )
        };
        // Someone you can't otherwise see shows only as the name you typed.
        let picture = match &r.user {
            Some(user) => self.picture(user, false),
            None => div()
                .size(px(PICTURE))
                .rounded_full()
                .bg(c.panel)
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
        self.person_row(
            format!("outgoing-{ix}").into(),
            label,
            picture,
            to,
            detail,
            vec![cancel],
        )
        .into_any_element()
    }

    fn render_lists(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let lists = &self.lists;
        if super::nobody(lists) {
            return empty_state(
                Icon::AddFriend,
                "No friends yet",
                Some(
                    "Add someone by their username. They'll see your request and can accept \
                     it."
                    .into(),
                ),
                &t,
            )
            .id("friends-empty")
            .role(Role::Status)
            .aria_label("No friends yet")
            .into_any_element();
        }
        let now = now_ms();
        let mut sections = Vec::new();
        if !lists.incoming.is_empty() {
            let rows = lists
                .incoming
                .iter()
                .enumerate()
                .map(|(i, r)| self.render_incoming(i, r, now, cx))
                .collect();
            let title = format!("Friend requests · {}", lists.incoming.len());
            sections.push(self.section("friends-incoming", &title, rows));
        }
        let (online, offline) = split_by_presence(lists, |u| self.status_of(u));
        if !lists.friends.is_empty() {
            let mut rows: Vec<AnyElement> = online
                .iter()
                .enumerate()
                .map(|(i, u)| self.render_friend(i, u, cx))
                .collect();
            if online.is_empty() {
                rows.push(
                    div()
                        .id("friends-none-online")
                        .role(Role::Status)
                        .aria_label("None of your friends are online right now.")
                        .px(Theme::space(3))
                        .py(Theme::space(2))
                        .text_size(px(t.size.small))
                        .text_color(t.colors.muted)
                        .child("None of your friends are online right now.")
                        .into_any_element(),
                );
            }
            let title = format!("Online · {}", online.len());
            sections.push(self.section("friends-online", &title, rows));
        }
        if !offline.is_empty() {
            let rows = offline
                .iter()
                .enumerate()
                .map(|(i, u)| self.render_friend(online.len() + i, u, cx))
                .collect();
            let title = format!("Offline · {}", offline.len());
            sections.push(self.section("friends-offline-list", &title, rows));
        }
        if !lists.outgoing.is_empty() {
            let rows = lists
                .outgoing
                .iter()
                .enumerate()
                .map(|(i, r)| self.render_outgoing(i, r, now, cx))
                .collect();
            let title = format!("Sent · {}", lists.outgoing.len());
            sections.push(self.section("friends-outgoing", &title, rows));
        }
        div()
            .id("friends-lists")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .children(sections)
            .into_any_element()
    }
}

/// Your friends online and the rest, each by name.
pub(crate) fn split_by_presence(
    lists: &FriendsResponse,
    status_of: impl Fn(UserId) -> yapp_domain::Status,
) -> (Vec<UserDto>, Vec<UserDto>) {
    let (mut online, mut offline): (Vec<UserDto>, Vec<UserDto>) = lists
        .friends
        .iter()
        .map(|f| f.user.clone())
        .partition(|u| is_online(status_of(u.id)));
    online.sort_by(by_name);
    offline.sort_by(by_name);
    (online, offline)
}

/// `at` in milliseconds since the epoch, as the time words want it.
fn ms(at: time::OffsetDateTime) -> i64 {
    (at.unix_timestamp_nanos() / 1_000_000) as i64
}

impl Focusable for FriendsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FriendsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.set_scale(window.scale_factor());
        let header = self.render_header(cx);
        let offline = self.render_offline();
        let error = self.render_error();
        let body = self.render_lists(cx);
        // Tab and Shift+Tab walk the page's buttons, going round inside it.
        crate::form::trap_focus(div().id("friends-page"), &self.focus)
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(offline)
            .children(error)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::{offline_client, run_jobs_until};
    use crate::friends::tests::{incoming, lists, outgoing, person};

    struct Opened<'a> {
        view: Entity<FriendsPage>,
        cx: &'a mut VisualTestContext,
        heard: Rc<RefCell<Vec<String>>>,
        asked: Rc<RefCell<Vec<Confirmation>>>,
        rt: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    /// The page showing `shown`, for an offline client (no server, so it has no friends
    /// feature: client-core refuses every action itself, without the network).
    fn open(cx: &mut TestAppContext, shown: FriendsResponse) -> Opened<'_> {
        let (rt, client, dir) = offline_client();
        let handle = rt.handle().clone();
        let (view, cx) = cx.add_window_view(move |_, cx| {
            FriendsPage::new(handle, client, Theme::load(false), shown, cx)
        });
        let heard: Rc<RefCell<Vec<String>>> = Rc::default();
        let asked: Rc<RefCell<Vec<Confirmation>>> = Rc::default();
        let (log, questions) = (heard.clone(), asked.clone());
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &FriendsEvent, _| {
                log.borrow_mut().push(match event {
                    FriendsEvent::Message(_) => "message".to_owned(),
                    FriendsEvent::AddFriend => "add".to_owned(),
                    FriendsEvent::Confirm(c) => {
                        questions.borrow_mut().push(c.clone());
                        format!("confirm: {}", c.ask.title)
                    }
                });
            })
            .detach();
        });
        cx.run_until_parked();
        Opened {
            view,
            cx,
            heard,
            asked,
            rt,
            _dir: dir,
        }
    }

    fn click(o: &mut Opened<'_>, selector: &'static str) {
        let at =
            o.cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} drawn"));
        o.cx.simulate_click(at.center(), gpui::Modifiers::none());
        o.cx.run_until_parked();
    }

    /// Wait for client-core's answer to reach the page.
    fn settle(o: &mut Opened<'_>) {
        let view = o.view.clone();
        let done = run_jobs_until(&o.rt, o.cx, |cx| {
            cx.update(|_, cx| view.read(cx).acting.is_none())
        });
        assert!(done, "the answer never came back");
    }

    fn error(o: &mut Opened<'_>) -> Option<String> {
        o.cx.update(|_, cx| o.view.read(cx).error.clone())
    }

    fn labels(tree: &a11y_tree::A11yTree, role: &str) -> Vec<String> {
        tree.with_role(role)
            .iter()
            .filter_map(|n| n.label.clone())
            .collect()
    }

    /// Mira asks you, Tom and Ida are friends (offline here: nobody's online), and you
    /// asked @zed (whom you can't see) and Ola (whom you can).
    fn everyone() -> FriendsResponse {
        let (tom, ida, mira, ola) = (person("Tom"), person("Ida"), person("Mira"), person("Ola"));
        let mut all = lists(&[&tom, &ida]);
        all.incoming.push(incoming(&mira));
        all.outgoing.push(outgoing("zed", None));
        all.outgoing.push(outgoing("ola", Some(&ola)));
        all
    }

    #[gpui::test]
    fn with_nobody_it_says_how_to_add_someone(cx: &mut TestAppContext) {
        let o = open(cx, lists(&[]));
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.labelled("No friends yet").role, "Status");
        assert!(tree.with_role("ListItem").is_empty());
        assert_eq!(tree.labelled("Add friend").role, "Button");
    }

    #[gpui::test]
    fn each_section_shows_who_is_in_it_and_only_when_someone_is(cx: &mut TestAppContext) {
        let o = open(cx, everyone());
        let tree = a11y_tree::tree(o.cx);
        // Nobody is online for an offline client: Online says so, everyone's in Offline.
        assert_eq!(
            labels(&tree, "List"),
            [
                "Friend requests · 1",
                "Online · 0",
                "Offline · 2",
                "Sent · 2"
            ]
        );
        tree.labelled("None of your friends are online right now.");
        let items = labels(&tree, "ListItem");
        assert!(
            items[0].starts_with("Mira (@mira) asked to be friends, "),
            "{items:?}"
        );
        // By name, with the status in words.
        assert_eq!(items[1], "Ida (@ida), Offline");
        assert_eq!(items[2], "Tom (@tom), Offline");
        // A stranger shows only as the name typed; someone you can see, by name.
        assert!(items[3].starts_with("Request to @zed, sent "), "{items:?}");
        assert!(items[4].starts_with("Request to Ola, sent "), "{items:?}");
        // Each answer names the person.
        for button in [
            "Accept Mira's friend request",
            "Decline Mira's friend request",
            "Message Ida",
            "Remove Ida as a friend",
            "Cancel your request to @zed",
            "Cancel your request to Ola",
        ] {
            assert_eq!(tree.labelled(button).role, "Button", "{button}");
        }
        // Offline, calmly: the list kept from last time.
        assert_eq!(
            tree.labelled("You're offline. This is your list from when you were last connected.")
                .role,
            "Status"
        );
    }

    #[gpui::test]
    fn friends_who_are_around_show_under_online_with_their_status(cx: &mut TestAppContext) {
        let o = open(cx, everyone());
        let (ida, tom) = o.cx.update(|_, cx| {
            let lists = &o.view.read(cx).lists;
            (lists.friends[1].user.id, lists.friends[0].user.id)
        });
        o.cx.update(|_, cx| {
            o.view.update(cx, |p, cx| {
                p.statuses.insert(ida, yapp_domain::Status::DoNotDisturb);
                p.statuses.insert(tom, yapp_domain::Status::Offline);
                cx.notify()
            })
        });
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(
            labels(&tree, "List"),
            [
                "Friend requests · 1",
                "Online · 1",
                "Offline · 1",
                "Sent · 2"
            ]
        );
        let items = labels(&tree, "ListItem");
        assert_eq!(items[1], "Ida (@ida), Do not disturb");
        assert_eq!(items[2], "Tom (@tom), Offline");
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.label.as_deref() == Some("None of your friends are online right now.")),
            "someone is"
        );
    }

    #[gpui::test]
    fn after_an_action_goes_through_the_page_has_the_keys(cx: &mut TestAppContext) {
        cx.update(crate::form::bind_keys);
        let o = open(cx, everyone());
        let focus = o.cx.update(|_, cx| o.view.read(cx).focus.clone());
        o.cx.update(|window, cx| window.focus(&focus, cx));
        // To Remove Ida, as a keyboard user would (Add, Accept, Decline, Message, Remove).
        for _ in 0..5 {
            o.cx.simulate_keystrokes("tab");
        }
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        assert_eq!(
            on.and_then(|n| n.label.as_deref()),
            Some("Remove Ida as a friend")
        );
        // Removed (the offline client's lists are empty): her row and its button go.
        let ida =
            o.cx.update(|_, cx| o.view.read(cx).lists.friends[1].user.clone());
        o.cx.update(|window, cx| {
            o.view
                .update(cx, |p, cx| p.done(&Action::Remove(ida), Ok(()), window, cx))
        });
        o.cx.run_until_parked();
        let page_has_it = o.cx.update(|window, _| focus.is_focused(window));
        assert!(page_has_it, "the page took the keys");
        o.cx.simulate_keystrokes("tab");
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        assert_eq!(on.and_then(|n| n.label.as_deref()), Some("Add friend"));
    }

    #[gpui::test]
    fn requests_alone_show_without_friends_sections(cx: &mut TestAppContext) {
        let mut only = lists(&[]);
        only.incoming.push(incoming(&person("Mira")));
        let o = open(cx, only);
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(labels(&tree, "List"), ["Friend requests · 1"]);
    }

    #[test]
    fn friends_online_come_first_by_name() {
        let (tom, ida, ola) = (person("Tom"), person("ida"), person("Ola"));
        let all = lists(&[&tom, &ida, &ola]);
        let around = [tom.id, ida.id];
        let (online, offline) = split_by_presence(&all, |u| match around.contains(&u) {
            true => yapp_domain::Status::Idle,
            false => yapp_domain::Status::Offline,
        });
        let names = |v: &[UserDto]| v.iter().map(|u| u.username.clone()).collect::<Vec<_>>();
        assert_eq!(names(&online), ["ida", "tom"]);
        assert_eq!(names(&offline), ["ola"]);
    }

    #[gpui::test]
    fn accept_asks_client_core_to_accept(cx: &mut TestAppContext) {
        let mut o = open(cx, everyone());
        click(&mut o, "friend-accept-0");
        assert!(matches!(
            o.cx.update(|_, cx| o.view.read(cx).acting.clone()),
            Some(Action::Accept(u)) if u.username == "mira"
        ));
        settle(&mut o);
        let e = error(&mut o).expect("offline, it can't");
        assert_eq!(
            e,
            format!(
                "Couldn't accept Mira's request: {}",
                crate::friends::OFFLINE
            )
        );
    }

    #[gpui::test]
    fn decline_asks_client_core_to_decline(cx: &mut TestAppContext) {
        let mut o = open(cx, everyone());
        click(&mut o, "friend-decline-0");
        settle(&mut o);
        let e = error(&mut o).expect("without the feature, client-core says no");
        assert!(e.starts_with("Couldn't decline Mira's request: "), "{e}");
        assert!(o.heard.borrow().is_empty(), "nothing asked first");
    }

    #[gpui::test]
    fn cancel_asks_client_core_to_cancel_by_the_requests_id(cx: &mut TestAppContext) {
        let shown = everyone();
        let id = shown.outgoing[0].id;
        let mut o = open(cx, shown);
        click(&mut o, "friend-cancel-0");
        assert!(matches!(
            o.cx.update(|_, cx| o.view.read(cx).acting.clone()),
            Some(Action::Cancel { id: sent, .. }) if sent == id
        ));
        settle(&mut o);
        let e = error(&mut o).expect("without the feature, client-core says no");
        assert!(
            e.starts_with("Couldn't cancel your request to @zed: "),
            "{e}"
        );
    }

    #[gpui::test]
    fn remove_asks_first_then_asks_client_core(cx: &mut TestAppContext) {
        let mut o = open(cx, everyone());
        click(&mut o, "friend-remove-0");
        assert_eq!(*o.heard.borrow(), ["confirm: Remove Ida as a friend?"]);
        assert!(
            o.cx.update(|_, cx| o.view.read(cx).acting.is_none()),
            "nothing sent before yes"
        );
        let yes = o.asked.borrow_mut().pop().expect("the question");
        o.cx.update(|window, cx| (yes.on_yes)(window, cx));
        settle(&mut o);
        let e = error(&mut o).expect("without the feature, client-core says no");
        assert!(e.starts_with("Couldn't remove Ida as a friend: "), "{e}");
    }

    #[gpui::test]
    fn message_and_add_friend_go_to_the_shell(cx: &mut TestAppContext) {
        let mut o = open(cx, everyone());
        click(&mut o, "friend-message-0");
        click(&mut o, "friends-add");
        assert_eq!(*o.heard.borrow(), ["message", "add"]);
    }

    #[gpui::test]
    fn new_lists_show_at_once(cx: &mut TestAppContext) {
        let o = open(cx, lists(&[]));
        assert!(a11y_tree::tree(o.cx).with_role("ListItem").is_empty());
        // What the shell does on FriendsChanged: Mira accepted, and Ola asks.
        let (mira, ola) = (person("Mira"), person("Ola"));
        let mut now = lists(&[&mira]);
        now.incoming.push(incoming(&ola));
        o.cx.update(|_, cx| o.view.update(cx, |p, cx| p.set_lists(now, cx)));
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(
            labels(&tree, "List"),
            ["Friend requests · 1", "Online · 0", "Offline · 1"]
        );
        tree.labelled("Accept Ola's friend request");
        tree.labelled("Message Mira");
    }

    #[gpui::test]
    fn tab_walks_every_button_in_reading_order(cx: &mut TestAppContext) {
        cx.update(crate::form::bind_keys);
        let o = open(cx, everyone());
        let focus = o.cx.update(|_, cx| o.view.read(cx).focus.clone());
        o.cx.update(|window, cx| window.focus(&focus, cx));
        let mut seen = Vec::new();
        for _ in 0..10 {
            o.cx.simulate_keystrokes("tab");
            let tree = a11y_tree::tree(o.cx);
            let focused = tree.focus.clone().expect("something has the keys");
            let node = tree
                .nodes
                .iter()
                .find(|n| n.key == focused)
                .expect("in the tree");
            seen.push(node.label.clone().unwrap_or_default());
        }
        assert_eq!(
            seen,
            [
                "Add friend",
                "Accept Mira's friend request",
                "Decline Mira's friend request",
                "Message Ida",
                "Remove Ida as a friend",
                "Message Tom",
                "Remove Tom as a friend",
                "Cancel your request to @zed",
                "Cancel your request to Ola",
                "Add friend",
            ],
            "and round again"
        );
    }
}
