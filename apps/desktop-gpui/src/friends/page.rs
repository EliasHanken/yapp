//! The Friends page, in the main area: a field to find someone, and its tabs. **Online** has
//! the voice rooms friends are in, with Join ([`super::rooms`]), then the friends who are
//! here, then the rest, folded; **All** has everyone by name; **Requests** is the requests'
//! own page (`crate::dm_requests`), which has the same top ([`super::top`]).
//!
//! A row opens your conversation. What else there is, Wave, Message and ⋯ (their person
//! menu, with Call and Remove friend), shows on the row under the pointer or with the keys.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, Role, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, container_query, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::waves::Wave;
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, Status, UserId};
use yapp_protocol::friends::FriendsResponse;
use yapp_protocol::http::UserDto;
use yapp_protocol::profile::StatusTextDto;

use super::people::{Does, Has, People, settle};
use super::top::{self, Counts, Fit, Tab};
use super::up_for::{Together, by_names, is_called, may_wave, room_of, sorted};
use super::up_for::{wave_label, wave_word};
use crate::avatar::{self, ProfileImages};
use crate::blocking::shown_name;
use crate::call_in_view::{beside_call, redraw_after_this};
use crate::icons::{Icon, icon};
use crate::search::{SelectNext, SelectPrev};
use crate::shell::input_colors;
use crate::status_sentence::{EndTimer, Sentence};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::button;
use crate::ui::empty_state::{empty_state, moves_row, not_connected};
use crate::ui::focus::reachable;
use crate::ui::grid::{self, GridKey, Step, Went};
use crate::ui::icon_button::icon_button;
use crate::ui::menu::{ShowMenu, UnderButton};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::ui::steady::Steady;
use crate::ui::tabs::Tabs;

/// A picture on the page, in points.
pub(super) const PICTURE: f32 = AvatarSize::Message.px();
/// A person's row.
const ROW: f32 = 46.0;
/// Between the columns.
pub(super) const BETWEEN: f32 = 12.0;
/// With more friends than this, those who aren't here are folded away at first.
const FEW: usize = 12;

/// The field to find a friend: ↓ goes to who was found.
pub(crate) const FIND_CONTEXT: &str = "FindFriend";

/// The lists: who's here (or everyone, or who was found), and who isn't.
const HERE: usize = 0;
const AWAY: usize = 1;

/// What the page tells the shell.
pub(crate) enum FriendsEvent {
    /// Open (or start) your conversation with this friend.
    Message(UserId),
    /// Open the Add friend dialog.
    AddFriend,
    /// Go to the Requests tab, which keeps the keys if they were on the tabs.
    OpenRequests { keys: bool },
    /// A right-click on a friend: their person menu, at this point in the window.
    PersonMenu(UserDto, gpui::Point<Pixels>),
    /// A click on a friend's ⋯: the same menu, at this point under it.
    More(UserDto, gpui::Point<Pixels>, ClickEvent),
    /// Join this voice room.
    Join(ChannelId),
    /// Wave at this friend, or back.
    Wave(UserId),
}

impl EventEmitter<FriendsEvent> for FriendsPage {}

pub struct FriendsPage {
    pub(super) theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// As the shell last passed them on from client-core.
    pub(super) lists: FriendsResponse,
    /// The rooms they're in, as the shell last saw.
    pub(super) rooms: Vec<Together>,
    /// What keeps each room's Join from being pressed by accident.
    pub(super) joins: HashMap<ChannelId, Steady>,
    /// How many message requests wait, besides the friend requests in `lists`.
    message_requests: usize,
    tab: Tab,
    tabs: Tabs,
    find: Entity<TextInput>,
    typed: String,
    /// Whether those who aren't here are unfolded, once you've said.
    unfolded: Option<bool>,
    pub(super) people: [People; 2],
    /// Whose row the pointer is on.
    pointed: Option<UserId>,
    /// Where the row with the keys is, for its menu.
    row_with_keys: UnderButton,
    scroll: ScrollHandle,
    images: ProfileImages,
    /// Whether your call's picture is beside it.
    beside_call: bool,
    /// Redraws the page when the next of the status sentences on it ends.
    sentences_end: EndTimer,
    focus: FocusHandle,
    _subs: [Subscription; 3],
    link: Link,
    /// How everybody who isn't offline showed at the last draw with a connection.
    last_seen: HashMap<UserId, (Status, Option<StatusTextDto>)>,
    /// The rooms as the shell last said, while those drawn are from before the connection went.
    newer_rooms: Option<Vec<Together>>,
    /// Statuses to show instead of client-core's, which an offline client can't be told.
    #[cfg(test)]
    pub(super) statuses: HashMap<UserId, Status>,
}

/// How long the page is as it was after the connection went: most are back by then, and the
/// lists would jump twice for nothing.
const BLINK: Duration = Duration::from_secs(5);

/// The connection, as the page goes by it.
enum Link {
    Up,
    /// It just went.
    Blinks(#[expect(dead_code, reason = "dropped with it")] Task<()>),
    Down,
}

impl FriendsPage {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        lists: FriendsResponse,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = cx.new(|cx| {
            let mut input = TextInput::new("Find a friend", input_colors(&theme), cx);
            input.set_label("Find a friend by name", cx);
            input
        });
        let subs = [
            cx.subscribe(&find, |this: &mut Self, find, _: &Changed, cx| {
                this.typed = find.read(cx).text().trim().to_owned();
                this.back_to_top();
                cx.notify();
            }),
            cx.subscribe(&find, |this: &mut Self, _, _: &Submit, cx| {
                let found = this.people[HERE].shown.first().map(|user| user.id);
                if let Some(user) = found.filter(|_| this.is_finding()) {
                    cx.emit(FriendsEvent::Message(user));
                }
            }),
            cx.subscribe(&find, |this: &mut Self, _, _: &Cancel, cx| {
                this.stop_finding(cx)
            }),
        ];
        let scroll = ScrollHandle::new();
        let link = match client.connection() {
            ConnectionState::Online => Link::Up,
            _ => Link::Down,
        };
        let mut page = FriendsPage {
            link,
            last_seen: HashMap::new(),
            newer_rooms: None,
            theme,
            beside_call: false,
            rt,
            client,
            lists: super::no_lists(),
            rooms: Vec::new(),
            joins: HashMap::new(),
            message_requests: 0,
            tab: Tab::Online,
            tabs: Tabs::new(cx),
            find,
            typed: String::new(),
            unfolded: None,
            people: std::array::from_fn(|_| People::new(scroll.clone(), cx)),
            pointed: None,
            row_with_keys: UnderButton::default(),
            scroll,
            images: ProfileImages::default(),
            sentences_end: EndTimer::default(),
            focus: cx.focus_handle(),
            _subs: subs,
            #[cfg(test)]
            statuses: Default::default(),
        };
        page.set_lists(lists, cx);
        page
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        (self.find).update(cx, |find, cx| find.set_colors(input_colors(&theme), cx));
        cx.notify();
    }

    /// Show `lists`, as client-core now holds them.
    pub fn set_lists(&mut self, lists: FriendsResponse, cx: &mut Context<Self>) {
        self.lists = lists;
        self.fetch_pictures(cx);
        cx.notify();
    }

    /// Show who is in which voice room.
    pub(crate) fn set_rooms(&mut self, rooms: Vec<Together>, cx: &mut Context<Self>) {
        if matches!(self.link, Link::Blinks(_)) {
            self.newer_rooms = Some(rooms);
            return;
        }
        // One that goes comes back as something new.
        let joinable = |room: ChannelId| rooms.iter().any(|r| r.room == room && r.join.is_some());
        self.joins.retain(|room, _| joinable(*room));
        self.rooms = rooms;
        cx.notify();
    }

    /// Something else has the page's place: once the rooms are drawn again, Join turns up anew
    /// where you may be about to press something else.
    fn rooms_out_of_sight(&mut self) {
        self.joins.clear();
    }

    pub(crate) fn set_message_requests(&mut self, waiting: usize, cx: &mut Context<Self>) {
        self.message_requests = waiting;
        cx.notify();
    }

    /// Show `tab`, which is one of the page's own; with the keys on the tabs, if `keys`.
    pub(crate) fn show_tab(
        &mut self,
        tab: Tab,
        keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab = tab;
        self.stop_finding(cx);
        self.back_to_top();
        if keys {
            self.tabs.enter(window, cx);
        }
        cx.notify();
    }

    /// Other people are listed: begin at the first.
    fn back_to_top(&mut self) {
        self.scroll.set_offset(Default::default());
        for list in &mut self.people {
            list.begin();
        }
    }

    fn is_finding(&self) -> bool {
        !self.typed.is_empty()
    }

    fn stop_finding(&mut self, cx: &mut Context<Self>) {
        if self.is_finding() {
            self.typed.clear();
            self.find.update(cx, |find, cx| find.set_text("", cx));
            self.back_to_top();
        }
        cx.notify();
    }

    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let users = self.lists.friends.iter().map(|f| &f.user);
        let ids: std::collections::HashSet<_> = users.filter_map(|u| u.avatar).collect();
        for id in ids {
            self.images
                .picture(id, PICTURE, &self.client, &self.rt, cx, |p| &mut p.images);
        }
    }

    /// What `user` shows as.
    fn status_of(&self, user: UserId) -> Status {
        #[cfg(test)]
        if let Some(status) = self.statuses.get(&user) {
            return *status;
        }
        match self.link {
            Link::Blinks(_) => (self.last_seen.get(&user)).map_or(Status::Offline, |seen| seen.0),
            Link::Up | Link::Down => self.client.status_of(user),
        }
    }

    fn sentence_of(&self, user: UserId) -> Option<StatusTextDto> {
        match self.link {
            Link::Blinks(_) => self.last_seen.get(&user)?.1.clone(),
            Link::Up | Link::Down => self.client.status_text_of(user),
        }
    }

    /// Before each draw: how the connection is, and with one, how everybody shows.
    fn follow_link(&mut self, cx: &mut Context<Self>) {
        if self.client.connection() == ConnectionState::Online {
            self.link = Link::Up;
            let friends = self.lists.friends.iter().map(|f| f.user.id);
            let shown = friends.map(|id| (id, (self.status_of(id), self.sentence_of(id))));
            self.last_seen = (shown.filter(|(_, seen)| seen.0 != Status::Offline)).collect();
        } else if matches!(self.link, Link::Up) {
            self.link = Link::Blinks(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BLINK).await;
                let _ = this.update(cx, |this, cx| {
                    this.link = Link::Down;
                    cx.notify();
                });
            }));
        }
        if !matches!(self.link, Link::Blinks(_))
            && let Some(rooms) = self.newer_rooms.take()
        {
            self.set_rooms(rooms, cx);
        }
    }

    fn waves(&self, user: UserId) -> bool {
        self.client.wave_with(user) == Wave::Theirs
    }

    /// Whether it's known who's online: without a connection everyone shows as offline.
    fn knows_whos_online(&self) -> bool {
        !matches!(self.link, Link::Down)
    }

    fn counts(&self) -> Counts {
        let friends = self.lists.friends.iter();
        let online = friends.filter(|f| super::is_online(self.status_of(f.user.id)));
        Counts {
            online: self.knows_whos_online().then(|| online.count()),
            all: self.lists.friends.len(),
            requests: self.lists.incoming.len() + self.message_requests,
        }
    }

    pub(super) fn picture(&self, user: &UserDto) -> AnyElement {
        let ready = user
            .avatar
            .and_then(|id| self.images.ready_picture(id, PICTURE));
        avatar::avatar(user, ready, PICTURE)
    }

    /// Whether those who aren't here are listed.
    fn unfolded(&self) -> bool {
        (self.unfolded).unwrap_or(self.lists.friends.len() <= FEW)
    }

    /// Who is in each list, and how many aren't here.
    fn listed(&self) -> ([Vec<UserDto>; 2], usize) {
        if self.is_finding() {
            let mut found = by_names(&self.lists);
            found.retain(|user| is_called(user, &self.typed));
            return ([found, Vec::new()], 0);
        }
        if self.tab == Tab::All || !self.knows_whos_online() {
            return ([by_names(&self.lists), Vec::new()], 0);
        }
        let (status, waves) = (|u| self.status_of(u), |u| self.waves(u));
        let up_for = sorted(&self.lists, &self.rooms, status, waves);
        let away = up_for.away.len();
        let listed = match self.unfolded() {
            true => up_for.away,
            false => Vec::new(),
        };
        ([up_for.here, listed], away)
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        top::header(&self.theme, |add| {
            add.on_click(cx.listener(|_, _, _, cx| cx.emit(FriendsEvent::AddFriend)))
        })
    }

    /// Offline, the lists are the ones kept from the last connection: say so, calmly.
    fn render_offline(&self, fit: Fit) -> Option<impl IntoElement + use<>> {
        if self.knows_whos_online() {
            return None;
        }
        let t = self.theme;
        let words = "You're offline. This is your list from when you were last connected.";
        Some(
            // From where the search field begins.
            fit.edges(div())
                .id("friends-offline")
                .role(Role::Status)
                .aria_label(words)
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .pt(Theme::space(3))
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(
                    icon(Icon::Offline, 12.0, t.colors.muted)
                        .debug_selector(|| "friends-offline-sign".to_owned()),
                )
                .child(words),
        )
    }

    fn render_find(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let has_keys = self.find.focus_handle(cx).is_focused(window);
        let clear = icon_button("friends-find-clear", Icon::Close, "Show all again", &t)
            .size(px(20.0))
            .on_click(cx.listener(|this, _, window, cx| {
                this.stop_finding(cx);
                window.focus(&this.find.focus_handle(cx), cx);
            }));
        div()
            .id("friends-find")
            .debug_selector(|| "friends-find".to_owned())
            .key_context(FIND_CONTEXT)
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.people[HERE].grid.enter(window, cx);
                cx.notify();
            }))
            .on_action(|_: &SelectPrev, _, _| {})
            .flex_1()
            .min_w_0()
            .min_h(px(top::HIGH))
            .h(px(top::HIGH))
            .px(px(10.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(if has_keys { c.focus_ring } else { c.line })
            .bg(c.panel)
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(icon(Icon::Search, 14.0, c.muted).flex_none())
            .child(div().flex_1().min_w_0().child(self.find.clone()))
            .when(self.is_finding(), |d| d.child(clear))
            .into_any_element()
    }

    /// A tab was chosen, by the keys on them if `keys`.
    fn go(&mut self, tab: Tab, keys: bool, window: &mut Window, cx: &mut Context<Self>) {
        match tab {
            Tab::Requests => cx.emit(FriendsEvent::OpenRequests { keys }),
            tab => self.show_tab(tab, false, window, cx),
        }
    }

    fn render_bar(&self, fit: Fit, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity().downgrade();
        let (tab, counts) = (self.tab, self.counts());
        let go = move |tab, keys, window: &mut Window, cx: &mut App| {
            let _ = page.update(cx, |page, cx| page.go(tab, keys, window, cx));
        };
        let strip = top::strip(&self.tabs, tab, counts, fit, window, &self.theme, go);
        let anyone = !self.lists.friends.is_empty();
        let find = anyone.then(|| self.render_find(window, cx));
        top::bar(find, strip, fit).into_any_element()
    }

    /// Wave at `user`, or back; where you can't, nothing.
    fn offers_wave(&self, user: UserId) -> bool {
        let wave = self.client.wave_with(user);
        let in_a_room = room_of(&self.rooms, user).is_some() && wave != Wave::Theirs;
        !in_a_room && self.client.server_has_waves() && may_wave(self.status_of(user), wave)
    }

    fn render_wave(
        &self,
        ix: usize,
        user: &UserDto,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let (t, id, wave) = (&self.theme, user.id, self.client.wave_with(user.id));
        let (key, word) = ("friend-wave", wave_word(wave));
        let button = match wave {
            // It keeps its place, and the keys, while it rests.
            Wave::Yours => button::ghost_button(key, word, t).text_color(t.colors.muted),
            Wave::None | Wave::Theirs => button::secondary_button(key, word, t),
        };
        button
            .aria_label(SharedString::from(wave_label(wave, shown_name(user))))
            .debug_selector(move || format!("friend-wave-{ix}"))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(FriendsEvent::Wave(id))
            }))
    }

    /// The buttons at the end of a row: with the pointer or the keys there (`all`) every one,
    /// else the answer to a wave, and ⋯, which has the others: for a finger, and for a screen
    /// reader that reads on without moving the keys. Those with the keys on their row are Tab
    /// stops.
    fn render_buttons(
        &self,
        (n, ix): (usize, usize),
        user: &UserDto,
        (all, keyed): (bool, bool),
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let (t, id, name) = (&self.theme, user.id, shown_name(user));
        let list = &self.people[n];
        let held = |button: Stateful<gpui::Div>, does| match keyed {
            true => button.track_focus(list.button(does)),
            false => button.tab_stop(false),
        };
        let wave = self.offers_wave(id) && (all || self.waves(id));
        let wave = wave.then(|| held(self.render_wave(ix, user, cx), Does::Wave));
        let message = all.then(|| {
            let button = button::secondary_button("friend-message", "Message", t)
                .aria_label(SharedString::from(format!("Message {name}")))
                .debug_selector(move || format!("friend-message-{ix}"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    // Not also a click on the row around it.
                    cx.stop_propagation();
                    cx.emit(FriendsEvent::Message(id))
                }));
            held(button, Does::Message)
        });
        let more = {
            let (user, under) = (user.clone(), UnderButton::default());
            let button = icon_button("friend-more", Icon::More, "More", t)
                .aria_label(SharedString::from(format!("More for {name}")))
                .debug_selector(move || format!("friend-more-{ix}"))
                .relative()
                .child(under.watch())
                .on_click(cx.listener(move |_, click: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(FriendsEvent::More(user.clone(), under.at(), click.clone()))
                }));
            held(button, Does::More)
        };
        let leave = |step: Option<Step>| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.leave_button(n, step, window, cx)
            }
        };
        let (back, up, down) = (leave(None), leave(Some(Step::Up)), leave(Some(Step::Down)));
        div()
            .id("friend-buttons")
            .key_context(crate::panels::BUTTON_CONTEXT)
            .on_action(cx.listener(move |this, _: &grid::Left, window, cx| back(this, window, cx)))
            .on_action(cx.listener(move |this, _: &grid::Up, window, cx| up(this, window, cx)))
            .on_action(cx.listener(move |this, _: &grid::Down, window, cx| down(this, window, cx)))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .children(wave)
            .children(message)
            .child(more)
    }

    /// From a button to its row, and on by `step`.
    fn leave_button(
        &mut self,
        n: usize,
        step: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.people[n].grid.enter(window, cx);
        if let Some(step) = step {
            self.step(n, step, window, cx);
        }
        cx.notify();
    }

    /// The keys go on by `step` in list `n`: past its end to the other, or to the field.
    fn step(&mut self, n: usize, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        match (self.people[n].grid.step(step), n) {
            (Went::Above, AWAY) if self.people[HERE].grid.enter(window, cx) => {
                self.people[HERE].grid.step(Step::Last);
            }
            (Went::Above, _) => window.focus(&self.find.focus_handle(cx), cx),
            (Went::Below, HERE) if self.people[AWAY].grid.enter(window, cx) => {
                self.people[AWAY].grid.step(Step::First);
            }
            // Nobody's beside them, but their buttons are.
            (Went::Nowhere, _) if step == Step::Right => {
                let list = &self.people[n];
                let first = list.lit().map(|user| match self.offers_wave(user.id) {
                    true => Does::Wave,
                    false => Does::Message,
                });
                if let Some(first) = first {
                    let button = list.button(first).clone();
                    window.focus(&button, cx);
                }
            }
            _ => {}
        }
    }

    fn person_key(&mut self, n: usize, key: GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Pick => {
                if let Some(user) = self.people[n].lit().map(|user| user.id) {
                    cx.emit(FriendsEvent::Message(user));
                }
            }
            GridKey::Go(step) => self.step(n, step, window, cx),
        }
        cx.notify();
    }

    /// The friend `ix` on the page, who is in list `n` at `at`.
    fn render_friend(
        &self,
        (n, at, ix): (usize, usize, usize),
        user: &UserDto,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let (id, name) = (user.id, shown_name(user).to_owned());
        let status = self.status_of(id);
        let sentence =
            (self.sentence_of(id)).map(|s| Sentence::line_of(&s, OffsetDateTime::now_utc()));
        let detail = match room_of(&self.rooms, id) {
            _ if self.waves(id) => "Waves at you".to_owned(),
            Some(there) => format!("In {}", there.name),
            None if sentence.is_none() && !self.knows_whos_online() => {
                format!("@{}", user.username)
            }
            None => crate::status_sentence::shown(sentence.as_deref(), status),
        };
        let list = &self.people[n];
        let has = list
            .has_keys(window)
            .filter(|_| list.grid.lit() == Some(at));
        let label = match detail.strip_prefix('@') {
            Some(username) if username == user.username => format!("{name} (@{username})"),
            _ => format!("{name} (@{}), {detail}", user.username),
        };
        let row = div()
            .id(SharedString::from(format!("page-friend-{id}")))
            .debug_selector(move || format!("page-friend-{ix}"))
            .h(px(ROW))
            .min_w_0();
        let as_one = |row: Stateful<gpui::Div>| {
            (list.grid.cell(at, row, window, &t))
                .role(Role::ListItem)
                .aria_label(SharedString::from(label))
                .into_any_element()
        };
        // Out of view it keeps its place and its words, which is all anyone gets from it there.
        if has.is_none() && !list.grid.near(at) {
            let page = cx.entity().downgrade();
            let draw_it = move |cx: &mut App| {
                let _ = page.update(cx, |_, cx| cx.notify());
            };
            return as_one(row.relative().child(list.grid.wakes(draw_it)));
        }
        let all = has.is_some() || self.pointed == Some(id);
        let buttons = self.render_buttons((n, ix), user, (all, has.is_some()), cx);
        let picture = crate::status::with_status(self.picture(user), PICTURE, status, c.bg, &t);
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .line_height(px(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .line_height(px(16.0))
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(detail.clone()),
            );
        let row = row
            .px(px(9.0))
            .rounded(px(t.radius.md))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .when(has.is_some(), |d| {
                d.bg(c.hover).child(self.row_with_keys.watch())
            })
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                match over {
                    true => this.pointed = Some(id),
                    false if this.pointed == Some(id) => this.pointed = None,
                    false => return,
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(FriendsEvent::Message(id))))
            .on_mouse_down(gpui::MouseButton::Right, {
                let user = user.clone();
                cx.listener(move |_, press: &gpui::MouseDownEvent, window, cx| {
                    // The keys stay where they were: the menu gives them back there.
                    if window.focused(cx).is_some() {
                        window.prevent_default();
                    }
                    cx.emit(FriendsEvent::PersonMenu(user.clone(), press.position))
                })
            })
            .child(div().flex_none().child(picture))
            .child(words)
            .child(buttons);
        as_one(row)
    }

    /// List `n`, called `title`; `before` friends are listed above it.
    fn render_people(
        &self,
        n: usize,
        title: &str,
        before: usize,
        fit: Fit,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let list = &self.people[n];
        let rows: Vec<_> = (list.shown.iter().enumerate())
            .map(|(at, user)| self.render_friend((n, at, before + at), user, window, cx))
            .collect();
        let page = cx.entity().downgrade();
        let el = div().id(("friends-list", n));
        (list.grid)
            .frame(el, window, move |key, window, cx| {
                let _ = page.update(cx, |page, cx| page.person_key(n, *key, window, cx));
            })
            .role(Role::List)
            .aria_label(SharedString::from(title.to_owned()))
            .on_action(cx.listener(move |this, _: &ShowMenu, _, cx| {
                if let Some(user) = this.people[n].lit().cloned() {
                    cx.emit(FriendsEvent::PersonMenu(user, this.row_with_keys.at()));
                }
            }))
            .grid()
            .grid_cols(if fit.two { 2 } else { 1 })
            .gap_x(px(BETWEEN))
            .gap_y(px(2.0))
            .children(rows)
    }

    fn says(&self, id: &'static str, words: impl Into<SharedString>) -> AnyElement {
        let words = words.into();
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(words.clone())
            .text_size(px(self.theme.size.small))
            .text_color(self.theme.colors.muted)
            .child(words)
            .into_any_element()
    }

    /// Those who aren't here: how many, which folds and unfolds them.
    fn render_away(
        &self,
        away: usize,
        fit: Fit,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, unfolded) = (self.theme, self.unfolded());
        let title = format!("Offline · {away}");
        let glyph = match unfolded {
            true => Icon::Unfold,
            false => Icon::Disclose,
        };
        let heading = div()
            .id("friends-offline-fold")
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Offline, {away}")))
            .aria_expanded(unfolded)
            .debug_selector(|| "friends-offline-fold".to_owned())
            .map(reachable)
            .focus_visible(|s| s.border_color(t.colors.focus_ring))
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(px(t.radius.sm))
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(t.colors.hover))
            .child(icon(glyph, 14.0, t.colors.muted))
            .child(section_label(title.clone(), &t))
            .on_click(cx.listener(|this, _, _, cx| {
                this.unfolded = Some(!this.unfolded());
                cx.notify();
            }));
        let before = self.people[HERE].shown.len();
        let people = unfolded.then(|| self.render_people(AWAY, &title, before, fit, window, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(heading)
            .children(people)
            .into_any_element()
    }

    /// Everyone in list [`HERE`] under `title`.
    fn render_here(
        &self,
        title: String,
        fit: Fit,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label(title.clone(), &self.theme))
            .child(self.render_people(HERE, &title, 0, fit, window, cx))
            .into_any_element()
    }

    fn render_nobody(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let then = "Your friends show here once you are.";
        if matches!(self.link, Link::Down)
            && let Some(page) = not_connected(&self.client, then, &t)
        {
            return page.into_any_element();
        }
        let how = "Add someone by their username. They'll see your request and can accept it.";
        empty_state(Icon::AddFriend, "No friends yet", Some(how.into()), &t)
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
            .aria_label("No friends yet")
            .into_any_element()
    }

    /// What's under the tabs; `away` friends aren't here.
    fn render_lists(
        &mut self,
        away: usize,
        fit: Fit,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.lists.friends.is_empty() {
            return self.render_nobody(cx);
        }
        let everyone = self.tab == Tab::All || !self.knows_whos_online();
        if self.is_finding() || everyone {
            self.rooms_out_of_sight();
        }
        let n = self.people[HERE].shown.len();
        let mut sections: Vec<AnyElement> = Vec::new();
        if self.is_finding() {
            sections.push(match n {
                0 => {
                    let words = format!("No friend is called “{}”.", self.typed);
                    self.says("friends-none-found", words)
                }
                n => self.render_here(format!("Found · {n}"), fit, window, cx),
            });
        } else if everyone {
            sections.push(self.render_here(format!("All · {n}"), fit, window, cx));
        } else {
            sections.extend(self.render_rooms(fit, cx));
            if n > 0 {
                sections.push(self.render_here(format!("Online · {n}"), fit, window, cx));
            } else if self.rooms.is_empty() {
                let words = "None of your friends are online right now.";
                sections.push(self.says("friends-none-around", words));
            }
            if away > 0 {
                sections.push(self.render_away(away, fit, window, cx));
            }
        }
        let inside = fit.edges(div()).flex().flex_col().gap(Theme::space(6));
        div()
            .id("friends-lists")
            .flex_1()
            .min_h_0()
            .py(Theme::space(5))
            .child(inside.children(sections))
            .scrolls_with(&self.scroll, &self.theme)
            .into_any_element()
    }
}

impl Focusable for FriendsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FriendsPage {
    /// Your call's picture is beside what's under the header from now on, or isn't
    /// (`call_in_view.rs`).
    pub(crate) fn make_room_for_call(&mut self, gives: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.beside_call, gives) != gives {
            redraw_after_this(cx);
        }
    }
}

impl Render for FriendsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.set_scale(window.scale_factor());
        self.follow_link(cx);
        let friends = self.lists.friends.iter();
        let ends = friends.filter_map(|f| self.sentence_of(f.user.id)?.clear_at);
        self.sentences_end.follow(ends.min(), cx);
        let (now, away) = self.listed();
        settle(&mut self.people, now, &self.focus, window, cx);
        // They're not to be waved at any more: from that button to their row.
        for list in &self.people {
            let waves = list.has_keys(window) == Some(Has::Button(Does::Wave));
            if waves && !list.lit().is_some_and(|user| self.offers_wave(user.id)) {
                list.grid.enter(window, cx);
            }
        }
        let header = self.render_header(cx);
        let body = container_query(cx.processor(
            move |this, room: gpui::Size<Pixels>, window, cx| {
                let fit = Fit::of(room.width);
                let bar = this.render_bar(fit, window, cx);
                let lists = this.render_lists(away, fit, window, cx);
                let page = div().size_full().flex().flex_col();
                let offline = this.render_offline(fit);
                page.children(offline)
                    .child(bar)
                    .child(lists)
                    .into_any_element()
            },
        ));
        div()
            .id("friends-page")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(beside_call(
                self.beside_call,
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body.absolute().inset_0()),
            ))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::offline_client;
    use crate::friends::tests::{incoming, lists, person};

    struct Opened<'a> {
        view: Entity<FriendsPage>,
        cx: &'a mut VisualTestContext,
        heard: Rc<RefCell<Vec<String>>>,
        _rt: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    /// The page showing `shown`, for an offline client (no server, so it has no friends
    /// feature: client-core refuses every action itself, without the network).
    fn open(cx: &mut TestAppContext, shown: FriendsResponse) -> Opened<'_> {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = offline_client();
        client.pretend_online();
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
                    FriendsEvent::OpenRequests { keys } => format!("requests, keys: {keys}"),
                    FriendsEvent::PersonMenu(u, _) => format!("menu: {}", u.username),
                    FriendsEvent::More(u, ..) => format!("menu: {}", u.username),
                    FriendsEvent::Join(_) => "join".to_owned(),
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
            _rt: rt,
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

    fn labels(tree: &a11y_tree::A11yTree, role: &str) -> Vec<String> {
        tree.with_role(role)
            .iter()
            .filter_map(|n| n.label.clone())
            .collect()
    }

    /// Mira asks you, and Tom and Ida are friends: offline here, so nobody's online.
    fn everyone() -> FriendsResponse {
        let (tom, ida, mira) = (person("Tom"), person("Ida"), person("Mira"));
        let mut all = lists(&[&tom, &ida]);
        all.incoming.push(incoming(&mira));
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
    fn with_nobody_heard_of_and_no_connection_it_doesnt_say_you_have_no_friends(
        cx: &mut TestAppContext,
    ) {
        let o = open(cx, lists(&[]));
        let away = ConnectionState::Offline { retry_in_ms: 0 };
        o.view.update(o.cx, |p, cx| {
            p.client.pretend_connection(away);
            cx.notify();
        });
        o.cx.run_until_parked();
        let says = |cx: &mut VisualTestContext, title| a11y_tree::tree(cx).has("Status", title);
        assert!(says(o.cx, "No friends yet"), "not for a blink");
        o.cx.executor().advance_clock(BLINK);
        o.cx.run_until_parked();
        assert!(says(o.cx, "Not connected"));
        assert!(!says(o.cx, "No friends yet"));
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

    /// What has the keys, by name: in a list, who they're on.
    fn on(o: &mut Opened<'_>) -> String {
        let tree = a11y_tree::tree(o.cx);
        let lit = o.cx.update(|window, cx| {
            let page = o.view.read(cx);
            let mut lists = page.people.iter();
            let list = lists.find(|list| list.has_keys(window) == Some(Has::Row))?;
            Some(shown_name(list.lit()?).to_owned())
        });
        let focused = |n: &&a11y_tree::A11yNode| Some(&n.key) == tree.focus.as_ref();
        lit.unwrap_or_else(|| {
            let on = tree.nodes.iter().find(focused);
            on.and_then(|n| n.label.clone()).unwrap_or_default()
        })
    }

    fn press(o: &mut Opened<'_>, key: &'static str) -> String {
        match key {
            "tab" => crate::form::testing::step(o.cx),
            key => crate::reach_tests::press(o.cx, key),
        }
        on(o)
    }

    fn go_to(o: &mut Opened<'_>, who: &str) {
        for _ in 0..20 {
            if press(o, "tab") == who {
                return;
            }
        }
        panic!("Tab never reached {who}");
    }

    /// Many friends, `online` of whom are here: A00, A01 and on.
    fn many<'a>(cx: &'a mut TestAppContext, all: usize, online: usize) -> Opened<'a> {
        let people: Vec<UserDto> = (0..all).map(|n| person(&format!("A{n:02}"))).collect();
        let o = open(cx, lists(&people.iter().collect::<Vec<_>>()));
        o.cx.simulate_resize(gpui::size(px(1000.0), px(700.0)));
        o.cx.update(|_, cx| {
            o.view.update(cx, |page, cx| {
                let here = people.iter().take(online);
                page.statuses = here.map(|u| (u.id, yapp_domain::Status::Online)).collect();
                cx.notify();
            })
        });
        o.cx.run_until_parked();
        o
    }

    fn tabs(o: &mut Opened<'_>) -> Vec<String> {
        labels(&a11y_tree::tree(o.cx), "Tab")
    }

    #[gpui::test]
    fn friends_are_here_or_not_and_the_tabs_count_them(cx: &mut TestAppContext) {
        let mut o = open(cx, everyone());
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(labels(&tree, "List"), ["Offline · 2"]);
        tree.labelled("None of your friends are online right now.");
        // By name, with the status in words.
        let people = ["Ida (@ida), Offline", "Tom (@tom), Offline"];
        assert_eq!(labels(&tree, "ListItem"), people);
        assert_eq!(tabs(&mut o), ["Online, 0", "All, 2", "Requests, 1 waiting"]);

        let ida =
            o.cx.update(|_, cx| o.view.read(cx).lists.friends[1].user.id);
        o.cx.update(|_, cx| {
            o.view.update(cx, |p, cx| {
                p.statuses.insert(ida, yapp_domain::Status::DoNotDisturb);
                cx.notify()
            })
        });
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(labels(&tree, "List"), ["Online · 1", "Offline · 1"]);
        let people = ["Ida (@ida), Do not disturb", "Tom (@tom), Offline"];
        assert_eq!(labels(&tree, "ListItem"), people);
        assert_eq!(tabs(&mut o), ["Online, 1", "All, 2", "Requests, 1 waiting"]);
    }

    /// Without a connection everyone shows as offline, which isn't to say they are.
    #[gpui::test]
    fn offline_it_doesnt_say_who_is_online(cx: &mut TestAppContext) {
        let mut o = open(cx, everyone());
        let client = o.cx.update(|_, cx| {
            o.view.update(cx, |p, cx| {
                let ida = p.lists.friends.iter().find(|f| f.user.username == "ida");
                let ida = ida.expect("a friend").user.id;
                p.statuses.insert(ida, Status::Online);
                cx.notify();
                p.client.clone()
            })
        });
        o.cx.run_until_parked();
        client.pretend_connection(ConnectionState::Connecting);
        o.cx.update(|_, cx| o.view.update(cx, |_, cx| cx.notify()));
        o.cx.run_until_parked();
        // Not at once: it's often back in a moment.
        let before = a11y_tree::tree(o.cx);
        assert!(
            labels(&before, "List")
                .iter()
                .any(|list| list.starts_with("Online"))
        );
        assert_eq!(tabs(&mut o)[0], "Online, 1");
        o.cx.executor().advance_clock(BLINK);
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        let said = "You're offline. This is your list from when you were last connected.";
        assert_eq!(tree.labelled(said).role, "Status");
        assert!(!tree.has("Status", "None of your friends are online right now."));
        assert_eq!(labels(&tree, "List"), ["All · 2"]);
        assert_eq!(labels(&tree, "ListItem"), ["Ida (@ida)", "Tom (@tom)"]);
        assert_eq!(tabs(&mut o), ["Online", "All, 2", "Requests, 1 waiting"]);
        let mut left = |what| o.cx.debug_bounds(what).expect(what).left();
        assert_eq!(left("friends-offline-sign"), left("friends-find"));
    }

    #[gpui::test]
    fn of_many_friends_only_those_near_the_view_are_drawn_whole(cx: &mut TestAppContext) {
        let mut o = many(cx, 500, 0);
        click(&mut o, "friends-tab-all");
        let drawn = |o: &mut Opened<'_>, ix: usize| {
            o.cx.update(|_, cx| o.view.read(cx).people[HERE].grid.near(ix))
        };
        o.cx.update(|_, cx| o.view.update(cx, |_, cx| cx.notify()));
        o.cx.run_until_parked();
        assert!(drawn(&mut o, 0) && !drawn(&mut o, 499));
        // A screen reader still has them all.
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.with_role("ListItem").len(), 500);
        // The keys get to the last, and what's done with a row works there.
        go_to(&mut o, "A00");
        assert_eq!(press(&mut o, "end"), "A99");
        assert!(drawn(&mut o, 499) && !drawn(&mut o, 0));
        let last = o.cx.debug_bounds("page-friend-499").expect("the last");
        assert!(last.bottom() <= px(700.0), "{last:?}");
        o.cx.simulate_mouse_move(last.center(), None, gpui::Modifiers::none());
        o.cx.run_until_parked();
        assert!(o.cx.debug_bounds("friend-message-499").is_some());
        // The list gets short under it: who's there now is drawn at once.
        go_to(&mut o, "Find a friend by name");
        o.cx.simulate_input("a49");
        o.cx.run_until_parked();
        assert!(drawn(&mut o, 0));
    }

    #[gpui::test]
    fn with_many_friends_those_who_are_away_are_folded(cx: &mut TestAppContext) {
        let mut o = many(cx, 60, 14);
        let lists = |o: &mut Opened<'_>| labels(&a11y_tree::tree(o.cx), "List");
        assert_eq!(lists(&mut o), ["Online · 14"]);
        let fold = a11y_tree::tree(o.cx).labelled("Offline, 46").clone();
        assert_eq!(fold.role, "Button");
        click(&mut o, "friends-offline-fold");
        assert_eq!(lists(&mut o), ["Online · 14", "Offline · 46"]);
        click(&mut o, "friends-tab-all");
        assert_eq!(lists(&mut o), ["All · 60"]);
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.with_role("ListItem").len(), 60);
    }

    #[gpui::test]
    fn there_are_two_columns_where_there_is_room(cx: &mut TestAppContext) {
        let o = many(cx, 4, 4);
        let place = |o: &mut Opened<'_>, who: &'static str| o.cx.debug_bounds(who).expect(who);
        let mut o = o;
        let (first, second) = (
            place(&mut o, "page-friend-0"),
            place(&mut o, "page-friend-1"),
        );
        assert_eq!(first.top(), second.top());
        assert!(second.left() > first.right());
        assert_eq!(first.size.width, second.size.width);
        o.cx.simulate_resize(gpui::size(px(480.0), px(700.0)));
        let (first, second) = (
            place(&mut o, "page-friend-0"),
            place(&mut o, "page-friend-1"),
        );
        assert_eq!(first.left(), second.left());
        assert!(second.top() >= first.bottom());
        assert!(first.right() <= px(480.0));
        let (find, tabs) = (
            place(&mut o, "friends-find"),
            place(&mut o, "friends-tab-requests"),
        );
        assert!(tabs.top() >= find.bottom(), "under it");
        assert!(tabs.right() <= px(480.0));
    }

    #[gpui::test]
    fn the_arrows_go_through_both_columns_and_tab_to_the_buttons(cx: &mut TestAppContext) {
        let mut o = many(cx, 5, 4);
        go_to(&mut o, "A00");
        assert_eq!(press(&mut o, "right"), "A01");
        assert_eq!(press(&mut o, "down"), "A03");
        assert_eq!(press(&mut o, "left"), "A02");
        // Past the last row, to those who are away, and back.
        assert_eq!(press(&mut o, "down"), "A04");
        assert_eq!(press(&mut o, "up"), "A03");
        // Nobody's to the right: the buttons are.
        assert_eq!(press(&mut o, "right"), "Message A03");
        assert_eq!(press(&mut o, "tab"), "More for A03");
        assert_eq!(press(&mut o, "left"), "A03");
        assert_eq!(press(&mut o, "tab"), "Message A03");
        assert_eq!(press(&mut o, "up"), "A01");
        press(&mut o, "enter");
        assert_eq!(*o.heard.borrow(), ["message"]);
        assert_eq!(press(&mut o, "up"), "Find a friend by name");
        assert_eq!(press(&mut o, "down"), "A01");
    }

    #[gpui::test]
    fn the_menu_key_opens_the_menu_of_who_has_the_keys(cx: &mut TestAppContext) {
        let mut o = many(cx, 3, 3);
        go_to(&mut o, "A00");
        press(&mut o, "right");
        press(&mut o, "shift-f10");
        assert_eq!(*o.heard.borrow(), ["menu: a01"]);
    }

    #[gpui::test]
    fn the_keys_follow_a_friend_who_goes_away(cx: &mut TestAppContext) {
        let mut o = many(cx, 4, 3);
        go_to(&mut o, "A00");
        press(&mut o, "right");
        press(&mut o, "tab");
        let status = |o: &mut Opened<'_>, status| {
            o.cx.update(|_, cx| {
                o.view.update(cx, |p, cx| {
                    let user = by_names(&p.lists)[1].id;
                    p.statuses.insert(user, status);
                    cx.notify()
                })
            });
            o.cx.run_until_parked();
            on(o)
        };
        assert_eq!(status(&mut o, yapp_domain::Status::Offline), "Message A01");
        // Folded away, the keys stay in the list they were in.
        assert_eq!(status(&mut o, yapp_domain::Status::Online), "Message A01");
        o.cx.update(|_, cx| o.view.update(cx, |p, _| p.unfolded = Some(false)));
        assert_eq!(status(&mut o, yapp_domain::Status::Offline), "A02");
    }

    #[gpui::test]
    fn a_friend_is_found_by_name_also_one_who_is_away(cx: &mut TestAppContext) {
        let mut o = many(cx, 60, 2);
        go_to(&mut o, "Find a friend by name");
        o.cx.simulate_input("a4");
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(labels(&tree, "List"), ["Found · 10"]);
        assert_eq!(press(&mut o, "down"), "A40");
        assert_eq!(press(&mut o, "up"), "Find a friend by name");
        press(&mut o, "enter");
        assert_eq!(*o.heard.borrow(), ["message"]);
        o.cx.simulate_input("x");
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.labelled("No friend is called “a4x”.").role, "Status");
        press(&mut o, "enter");
        assert_eq!(o.heard.borrow().len(), 1, "there's nobody to write to");
        press(&mut o, "escape");
        assert_eq!(labels(&a11y_tree::tree(o.cx), "List"), ["Online · 2"]);
        assert_eq!(on(&mut o), "Find a friend by name");
    }

    #[gpui::test]
    fn other_names_found_are_gone_through_from_the_first(cx: &mut TestAppContext) {
        let mut o = many(cx, 20, 2);
        go_to(&mut o, "Find a friend by name");
        o.cx.simulate_input("a15");
        o.cx.run_until_parked();
        press(&mut o, "backspace");
        press(&mut o, "backspace");
        assert_eq!(press(&mut o, "down"), "A00", "whom Enter would write to");
    }

    #[gpui::test]
    fn the_tabs_are_one_stop_and_the_last_is_the_requests(cx: &mut TestAppContext) {
        let mut o = many(cx, 3, 2);
        go_to(&mut o, "Friends");
        press(&mut o, "right");
        assert_eq!(labels(&a11y_tree::tree(o.cx), "List"), ["All · 3"]);
        press(&mut o, "right");
        click(&mut o, "friends-tab-requests");
        assert_eq!(
            *o.heard.borrow(),
            ["requests, keys: true", "requests, keys: false"]
        );
    }

    #[gpui::test]
    fn without_friends_there_are_still_the_requests(cx: &mut TestAppContext) {
        let mut only = lists(&[]);
        only.incoming.push(incoming(&person("Mira")));
        let mut o = open(cx, only);
        assert_eq!(tabs(&mut o), ["Online, 0", "All, 0", "Requests, 1 waiting"]);
        assert!(o.cx.debug_bounds("friends-find").is_none());
        click(&mut o, "friends-first");
        click(&mut o, "friends-add");
        assert_eq!(*o.heard.borrow(), ["add", "add"]);
    }

    #[gpui::test]
    fn waves_are_offered_to_those_who_are_here_and_take_hellos(cx: &mut TestAppContext) {
        let people = ["Ada", "Bo", "Cy", "Di"].map(person);
        let mut o = open(cx, lists(&people.each_ref()));
        use yapp_domain::Status::{DoNotDisturb, Idle, Offline, Online};
        let shows = [Online, Idle, DoNotDisturb, Offline];
        let client = o.cx.update(|_, cx| {
            o.view.update(cx, |p, cx| {
                p.statuses = people.iter().map(|u| u.id).zip(shows).collect();
                cx.notify();
                p.client.clone()
            })
        });
        let offered = |o: &mut Opened<'_>| -> Vec<bool> {
            let offers = |p: &FriendsPage| people.iter().map(|u| p.offers_wave(u.id)).collect();
            o.cx.update(|_, cx| offers(o.view.read(cx)))
        };
        assert_eq!(offered(&mut o), [false; 4], "a server without waves");
        client.pretend_waves();
        assert_eq!(offered(&mut o), [true, true, false, false]);
        // The button is on the row the pointer is on.
        let row = o.cx.debug_bounds("page-friend-0").expect("Ada").center();
        assert!(o.cx.debug_bounds("friend-wave-0").is_none());
        o.cx.simulate_mouse_move(row, None, gpui::Modifiers::none());
        o.cx.run_until_parked();
        click(&mut o, "friend-wave-0");
        click(&mut o, "friend-message-0");
        assert_eq!(*o.heard.borrow(), ["wave", "message"], "not also the row");
        // Whoever waves can be answered, however they show, and without looking for it.
        client.pretend_wave(people[3].id);
        o.cx.update(|_, cx| o.view.update(cx, |_, cx| cx.notify()));
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(labels(&tree, "ListItem")[0], "Di (@di), Waves at you");
        tree.labelled("Di waves at you, wave back");
    }
}
