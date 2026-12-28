//! The Friends page, in the main area: your friends by what they're up for (`up_for`):
//! in a voice room, with Drop in; around, with Wave; and the rest. Each has Message and
//! ⋯, their person menu, with Call and Remove friend. Then the requests you sent
//! (Cancel). Sections, not tabs: one calm list, read top to bottom, with only the sections that have someone in them. Friend
//! requests waiting on you are answered on the Requests page (slice 4); while any wait,
//! a quiet line at the top says how many and opens it.
//!
//! A request you sent shows only that it went: whether it reached them is theirs
//! (docs/plans/2026-12-20-friends.md, "Finding someone by username").

use std::collections::HashMap;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::waves::Wave;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, FriendRequestId, UserId};
use yapp_protocol::friends::{FriendsResponse, OutgoingFriendRequestDto};
use yapp_protocol::http::UserDto;

use super::up_for::{InRoom, may_wave, sorted, wave_label, wave_word};
use crate::avatar::{self, ProfileImages};
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::message_list::now_ms;
use crate::room_row::all_of;
use crate::status_sentence::{EndTimer, Sentence};
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::avatar::AvatarSize;
use crate::ui::button;
use crate::ui::empty_state::{empty_state, moves_row};
use crate::ui::icon_button::icon_button;
use crate::ui::menu::UnderButton;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::ui::steady::Steady;

/// A picture on the page, in points.
const PICTURE: f32 = AvatarSize::Message.px();

/// What the page tells the shell.
pub(crate) enum FriendsEvent {
    /// Open (or start) your conversation with this friend.
    Message(UserId),
    /// Open the Add friend dialog.
    AddFriend,
    /// Open the Requests page, where friend requests waiting on you are answered.
    OpenRequests,
    /// A right-click on a friend: their person menu, at this point in the window.
    PersonMenu(UserDto, gpui::Point<gpui::Pixels>),
    /// A click on a friend's ⋯: the same menu, at this point under it.
    More(UserDto, gpui::Point<gpui::Pixels>, ClickEvent),
    /// Join the voice room a friend is in.
    DropIn(ChannelId),
    /// Wave at this friend, or back.
    Wave(UserId),
}

impl EventEmitter<FriendsEvent> for FriendsPage {}

/// What the page asks client-core to do, and to whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Cancel { id: FriendRequestId, to: String },
}

impl Action {
    /// What didn't happen, before the reason.
    fn failed(&self) -> String {
        match self {
            Action::Cancel { to, .. } => format!("Couldn't cancel your request to {to}"),
        }
    }
}

pub struct FriendsPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    /// As the shell last passed them on from client-core.
    pub(super) lists: FriendsResponse,
    /// Which of them are in a voice room, as the shell last saw.
    rooms: HashMap<UserId, InRoom>,
    /// What keeps each one's Drop in from being pressed by accident.
    drop_ins: HashMap<(UserId, ChannelId), Steady>,
    /// The action on its way: the page's buttons wait for it.
    pub(super) acting: Option<Action>,
    /// Why the last action didn't go through.
    pub(super) error: Option<String>,
    images: ProfileImages,
    /// Redraws the page when the next of the status sentences on it ends.
    sentences_end: EndTimer,
    focus: FocusHandle,
    task: Option<Task<()>>,
    /// Statuses to show instead of client-core's, which an offline client can't be told.
    #[cfg(test)]
    pub(super) statuses: HashMap<UserId, yapp_domain::Status>,
}

impl FriendsPage {
    pub fn new(
        rt: crate::job::Jobs,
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
            rooms: HashMap::new(),
            drop_ins: HashMap::new(),
            acting: None,
            error: None,
            images: ProfileImages::default(),
            sentences_end: EndTimer::default(),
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

    /// Show who is in which voice room.
    pub(crate) fn set_rooms(&mut self, rooms: HashMap<UserId, InRoom>, cx: &mut Context<Self>) {
        // One that goes comes back as something new, and so is one to another room.
        (self.drop_ins).retain(|(user, room), _| {
            (rooms.get(user)).is_some_and(|there| there.room == *room && there.join.is_some())
        });
        self.rooms = rooms;
        cx.notify();
    }

    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let ids: std::collections::HashSet<_> = self
            .lists
            .friends
            .iter()
            .map(|f| &f.user)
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

    /// Ask client-core to do `action`. Each call reads the lists again before it
    /// returns, so the page shows the change at once.
    pub(super) fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.acting.is_some() {
            return;
        }
        self.acting = Some(action.clone());
        self.error = None;
        let client = self.client.clone();
        let Action::Cancel { id, .. } = action;
        let job = self
            .rt
            .spawn(async move { client.cancel_friend_request(id).await });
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
            problem(e, &t)
                .flex_none()
                .px(Theme::space(4))
                .py(Theme::space(2))
                .text_size(px(t.size.small))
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

    /// A section's heading ("Around · 3") and its rows; `id` names it for a screen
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

    /// While friend requests wait on you: how many, as a quiet button to the Requests
    /// page, where they're answered.
    fn render_waiting(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let words = match self.lists.incoming.len() {
            0 => return None,
            1 => "1 friend request waiting".to_owned(),
            n => format!("{n} friend requests waiting"),
        };
        Some(
            div()
                .flex()
                .child(
                    button::ghost_button("friends-requests-waiting", words.clone(), &t)
                        .aria_label(SharedString::from(format!("{words}, open Requests")))
                        .debug_selector(|| "friends-requests-waiting".to_owned())
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(FriendsEvent::OpenRequests))),
                )
                .into_any_element(),
        )
    }

    /// Drop in on the friend `ix`, or nothing while you're there yourself.
    fn render_drop_in(
        &mut self,
        ix: usize,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let there = self.rooms.get(&user)?;
        let (room, word) = (there.room, there.join?);
        let label = match there.with.as_slice() {
            [] => format!("{word}: {}", there.name),
            with => format!("{word}: {} with {}", there.name, all_of(with)),
        };
        let steady = self.drop_ins.entry((user, room)).or_default().clone();
        // By the room too: a press begun on one room's button, or keys that are on it,
        // never do anything for another's.
        let id = SharedString::from(format!("friend-drop-in-{room}"));
        let button = button::secondary_button(id, word, &self.theme)
            .aria_label(SharedString::from(label))
            .debug_selector(move || format!("friend-drop-in-{ix}"));
        // Someone coming to a room puts it where another button was.
        let button = steady
            .watch(button)
            .on_click(cx.listener(move |_, click, _, cx| {
                cx.stop_propagation();
                if steady.meant(click) {
                    cx.emit(FriendsEvent::DropIn(room));
                }
            }));
        Some(button)
    }

    /// Wave at the friend `ix`, or back; where you can't, nothing.
    fn render_wave(
        &self,
        ix: usize,
        user: &UserDto,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let wave = self.client.wave_with(user.id);
        let in_a_room = self.rooms.contains_key(&user.id) && wave != Wave::Theirs;
        if in_a_room || !self.client.server_has_waves() || !may_wave(self.status_of(user.id), wave)
        {
            return None;
        }
        let (t, id) = (&self.theme, user.id);
        let (key, word) = ("friend-wave", wave_word(wave));
        let button = match wave {
            // It keeps its place, and the keys, while it rests.
            Wave::Yours => button::ghost_button(key, word, t).text_color(t.colors.muted),
            Wave::None | Wave::Theirs => button::secondary_button(key, word, t),
        };
        Some(
            button
                .aria_label(SharedString::from(wave_label(wave, shown_name(user))))
                .debug_selector(move || format!("friend-wave-{ix}"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(FriendsEvent::Wave(id))
                })),
        )
    }

    /// The row is known by the friend, and its buttons by the row: whoever comes online
    /// moves rows about, and the keys stay with the person they were on.
    fn render_friend(&mut self, ix: usize, user: &UserDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let name = shown_name(user).to_owned();
        let status = self.status_of(user.id);
        let sentence = (self.client.status_text_of(user.id))
            .map(|s| Sentence::line_of(&s, OffsetDateTime::now_utc()));
        let detail = match self.rooms.get(&user.id) {
            _ if self.client.wave_with(user.id) == Wave::Theirs => "Waves at you".to_owned(),
            Some(there) => there.line(),
            None => crate::status_sentence::shown(sentence.as_deref(), status),
        };
        let id = user.id;
        let message = button::secondary_button("friend-message", "Message", &t)
            .aria_label(SharedString::from(format!("Message {name}")))
            .debug_selector(move || format!("friend-message-{ix}"))
            .on_click(cx.listener(move |_, _, _, cx| {
                // Not also a click on the row around it.
                cx.stop_propagation();
                cx.emit(FriendsEvent::Message(id))
            }));
        let more = {
            let user = user.clone();
            let under = UnderButton::default();
            icon_button("friend-more", Icon::More, "More", &t)
                .aria_label(SharedString::from(format!("More for {name}")))
                .debug_selector(move || format!("friend-more-{ix}"))
                .relative()
                .child(under.watch())
                .on_click(cx.listener(move |_, click: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(FriendsEvent::More(user.clone(), under.at(), click.clone()))
                }))
        };
        let label = format!("{name} (@{}), {detail}", user.username);
        let buttons = [
            self.render_drop_in(ix, id, cx),
            self.render_wave(ix, user, cx),
            Some(message),
            Some(more),
        ];
        self.person_row(
            format!("page-friend-{id}").into(),
            label,
            self.picture(user, true),
            name,
            detail,
            buttons.into_iter().flatten().collect(),
        )
        .cursor_pointer()
        .debug_selector(move || format!("page-friend-{ix}"))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(FriendsEvent::Message(id))))
        .on_mouse_down(gpui::MouseButton::Right, {
            let user = user.clone();
            cx.listener(move |_, press: &gpui::MouseDownEvent, _, cx| {
                cx.emit(FriendsEvent::PersonMenu(user.clone(), press.position))
            })
        })
        .into_any_element()
    }

    /// `people`'s rows; `before` friends are listed above them.
    fn render_people(
        &mut self,
        people: &[UserDto],
        before: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        (people.iter().enumerate())
            .map(|(i, user)| self.render_friend(before + i, user, cx))
            .collect()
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

    fn render_lists(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let lists = self.lists.clone();
        let waiting = self.render_waiting(cx);
        if lists.friends.is_empty() && lists.outgoing.is_empty() {
            let empty = empty_state(
                Icon::AddFriend,
                "No friends yet",
                Some(
                    "Add someone by their username. They'll see your request and can accept \
                     it."
                    .into(),
                ),
                &t,
            )
            .children(moves_row([button::secondary_button(
                "friends-first",
                "Add a friend",
                &t,
            )
            .debug_selector(|| "friends-first".to_owned())
            .on_click(
                cx.listener(|_, _, _, cx| cx.emit(FriendsEvent::AddFriend)),
            )]))
            .id("friends-empty")
            .role(Role::Status)
            .aria_label("No friends yet");
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .children(waiting.map(|w| div().p(Theme::space(3)).child(w)))
                .child(empty)
                .into_any_element();
        }
        let now = now_ms();
        let mut sections: Vec<AnyElement> = waiting.into_iter().collect();
        let up_for = sorted(&lists, &self.rooms, |u| self.status_of(u));
        let (in_a_room, around) = (up_for.in_a_room.len(), up_for.around.len());
        if in_a_room > 0 {
            let rows = self.render_people(&up_for.in_a_room, 0, cx);
            let title = format!("In a room · {in_a_room}");
            sections.push(self.section("friends-in-a-room", &title, rows));
        }
        if around > 0 {
            let rows = self.render_people(&up_for.around, in_a_room, cx);
            let title = format!("Around · {around}");
            sections.push(self.section("friends-around", &title, rows));
        }
        if in_a_room + around == 0 && !lists.friends.is_empty() {
            let words = "None of your friends are around right now.";
            sections.push(
                div()
                    .id("friends-none-around")
                    .role(Role::Status)
                    .aria_label(words)
                    .px(Theme::space(3))
                    .text_size(px(t.size.small))
                    .text_color(t.colors.muted)
                    .child(words)
                    .into_any_element(),
            );
        }
        if !up_for.away.is_empty() {
            let rows = self.render_people(&up_for.away, in_a_room + around, cx);
            let title = format!("Away · {}", up_for.away.len());
            sections.push(self.section("friends-away", &title, rows));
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
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .children(sections)
            .scrolls(&t)
            .into_any_element()
    }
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
        let friends = self.lists.friends.iter();
        let ends = friends.filter_map(|f| self.client.status_text_of(f.user.id)?.clear_at);
        self.sentences_end.follow(ends.min(), cx);
        let header = self.render_header(cx);
        let offline = self.render_offline();
        let error = self.render_error();
        let body = self.render_lists(cx);
        div()
            .id("friends-page")
            .track_focus(&self.focus)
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
        rt: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    /// The page showing `shown`, for an offline client (no server, so it has no friends
    /// feature: client-core refuses every action itself, without the network).
    fn open(cx: &mut TestAppContext, shown: FriendsResponse) -> Opened<'_> {
        let (rt, client, dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(move |_, cx| {
            FriendsPage::new(handle, client, Theme::load(false), shown, cx)
        });
        let heard: Rc<RefCell<Vec<String>>> = Rc::default();
        let log = heard.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &FriendsEvent, _| {
                log.borrow_mut().push(match event {
                    FriendsEvent::Message(_) => "message".to_owned(),
                    FriendsEvent::AddFriend => "add".to_owned(),
                    FriendsEvent::OpenRequests => "requests".to_owned(),
                    FriendsEvent::PersonMenu(u, _) => format!("menu: {}", u.username),
                    FriendsEvent::More(u, ..) => format!("menu: {}", u.username),
                    FriendsEvent::DropIn(_) => "drop in".to_owned(),
                    FriendsEvent::Wave(_) => "wave".to_owned(),
                });
            })
            .detach();
        });
        cx.run_until_parked();
        Opened {
            view,
            cx,
            heard,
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
        // Mira's request is answered on the Requests page: here, only how many wait.
        assert_eq!(labels(&tree, "List"), ["Away · 2", "Sent · 2"]);
        tree.labelled("None of your friends are around right now.");
        assert_eq!(
            tree.labelled("1 friend request waiting, open Requests")
                .role,
            "Button"
        );
        let items = labels(&tree, "ListItem");
        // By name, with the status in words.
        assert_eq!(items[0], "Ida (@ida), Offline");
        assert_eq!(items[1], "Tom (@tom), Offline");
        // A stranger shows only as the name typed; someone you can see, by name.
        assert!(items[2].starts_with("Request to @zed, sent "), "{items:?}");
        assert!(items[3].starts_with("Request to Ola, sent "), "{items:?}");
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.label.as_deref() == Some("Accept Mira's friend request")),
            "not answered here"
        );
        // Each button names the person.
        for button in [
            "Message Ida",
            "More for Ida",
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
    fn friends_who_are_here_show_under_around_with_their_status(cx: &mut TestAppContext) {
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
            ["Around · 1", "Away · 1", "Sent · 2"]
        );
        let items = labels(&tree, "ListItem");
        assert_eq!(items[0], "Ida (@ida), Do not disturb");
        assert_eq!(items[1], "Tom (@tom), Offline");
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.label.as_deref() == Some("None of your friends are around right now.")),
            "someone is"
        );
    }

    #[gpui::test]
    fn after_an_action_goes_through_the_page_has_the_keys(cx: &mut TestAppContext) {
        let o = open(cx, everyone());
        let focus = o.cx.update(|_, cx| o.view.read(cx).focus.clone());
        o.cx.update(|window, cx| window.focus(&focus, cx));
        // To Cancel, as a keyboard user would: Add, the requests line, Message and ⋯ twice.
        for _ in 0..7 {
            crate::form::testing::step(o.cx);
        }
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        assert_eq!(
            on.and_then(|n| n.label.as_deref()),
            Some("Cancel your request to @zed")
        );
        // Cancelled (the offline client's lists are empty): its row and button go.
        let cancelled = Action::Cancel {
            id: o.cx.update(|_, cx| o.view.read(cx).lists.outgoing[0].id),
            to: "@zed".into(),
        };
        o.cx.update(|window, cx| {
            o.view
                .update(cx, |p, cx| p.done(&cancelled, Ok(()), window, cx))
        });
        o.cx.run_until_parked();
        let page_has_it = o.cx.update(|window, _| focus.is_focused(window));
        assert!(page_has_it, "the page took the keys");
        crate::form::testing::step(o.cx);
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        assert_eq!(on.and_then(|n| n.label.as_deref()), Some("Add friend"));
    }

    #[gpui::test]
    fn requests_alone_point_to_the_requests_page_over_the_empty_state(cx: &mut TestAppContext) {
        let mut only = lists(&[]);
        only.incoming.push(incoming(&person("Mira")));
        only.incoming.push(incoming(&person("Ola")));
        let mut o = open(cx, only);
        let tree = a11y_tree::tree(o.cx);
        assert!(labels(&tree, "List").is_empty());
        tree.labelled("No friends yet");
        tree.labelled("2 friend requests waiting, open Requests");
        assert_eq!(tree.buttons_in("No friends yet"), ["Add a friend"]);
        click(&mut o, "friends-requests-waiting");
        click(&mut o, "friends-first");
        assert_eq!(*o.heard.borrow(), ["requests", "add"]);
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
    fn waves_are_offered_to_those_who_are_here_and_take_hellos(cx: &mut TestAppContext) {
        let names = ["Ada", "Bo", "Cy", "Di"];
        let people = names.map(person);
        let mut o = open(cx, lists(&people.each_ref()));
        let shows = [
            yapp_domain::Status::Online,
            yapp_domain::Status::Idle,
            yapp_domain::Status::DoNotDisturb,
            yapp_domain::Status::Offline,
        ];
        let said = |o: &mut Opened<'_>| -> Vec<String> {
            o.cx.update(|_, cx| o.view.update(cx, |_, cx| cx.notify()));
            o.cx.run_until_parked();
            let buttons = labels(&a11y_tree::tree(o.cx), "Button");
            (buttons.into_iter())
                .filter(|b| b.contains("ave"))
                .collect()
        };
        o.cx.update(|_, cx| {
            o.view.update(cx, |p, _| {
                p.statuses = people.iter().map(|u| u.id).zip(shows).collect();
            })
        });
        assert!(said(&mut o).is_empty(), "a server without waves");
        let client = o.cx.update(|_, cx| o.view.read(cx).client.clone());
        client.pretend_waves();
        assert_eq!(said(&mut o), ["Wave at Ada", "Wave at Bo"]);
        // Whoever waves can be answered, however they show.
        client.pretend_wave(people[3].id);
        assert_eq!(
            said(&mut o),
            ["Wave at Ada", "Wave at Bo", "Di waves at you, wave back"]
        );
        click(&mut o, "friend-wave-0");
        assert_eq!(*o.heard.borrow(), ["wave"], "not also a click on the row");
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
        assert_eq!(labels(&tree, "List"), ["Away · 1"]);
        tree.labelled("1 friend request waiting, open Requests");
        tree.labelled("Message Mira");
    }

    #[gpui::test]
    fn tab_walks_every_button_in_reading_order(cx: &mut TestAppContext) {
        let o = open(cx, everyone());
        let focus = o.cx.update(|_, cx| o.view.read(cx).focus.clone());
        o.cx.update(|window, cx| window.focus(&focus, cx));
        let mut seen = Vec::new();
        for _ in 0..9 {
            crate::form::testing::step(o.cx);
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
                "1 friend request waiting, open Requests",
                "Message Ida",
                "More for Ida",
                "Message Tom",
                "More for Tom",
                "Cancel your request to @zed",
                "Cancel your request to Ola",
                "Add friend",
            ],
            "and round again"
        );
    }

    #[gpui::test]
    fn a_right_click_on_a_friend_asks_for_their_menu(cx: &mut TestAppContext) {
        let o = open(cx, everyone());
        let row = o.cx.debug_bounds("page-friend-0").expect("Ida's row");
        o.cx.simulate_mouse_down(
            row.center(),
            gpui::MouseButton::Right,
            gpui::Modifiers::none(),
        );
        o.cx.run_until_parked();
        assert_eq!(*o.heard.borrow(), ["menu: ida"]);
    }
}
