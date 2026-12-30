//! Friends (`friends.v1`, docs/plans/2026-12-20-friends.md, slices 3 and 4): a
//! **Friends** group at the top of Direct messages with the friends who are online (up
//! to [`SIDEBAR_ONLINE`]) and a row that opens the Friends page ([`page`]) in the main
//! area; the **Add friend** dialog ([`add`]), by exact username; and friendship from a
//! person's menu and card ([`acting`]). Friend requests waiting on you are answered on
//! the Requests page (`crate::dm_requests`), with message requests.
//!
//! Everything shown comes from client-core's lists ([`ClientHandle::friend_lists`]),
//! cached there, so the group and the page draw at once on launch, offline too. The
//! shell reads them again on every `FriendsChanged` and passes them on; statuses are
//! read while drawing, so presence follows `PresenceChanged` like the rest of the
//! sidebar. On a server without friends, none of it shows.
//!
//! As with the requests page, the channel you were in stays chosen underneath while the
//! Friends page is open, but isn't read, marked read or counted as on screen.

mod acting;
mod add;
mod page;
mod people;
mod rooms;
#[cfg(test)]
mod shell_tests;
pub(crate) mod top;
mod up_for;
#[cfg(test)]
mod up_for_tests;

pub(crate) use acting::FriendAction;
pub(crate) use add::{AddFriendDialog, AddFriendEvent};
pub(crate) use page::{FIND_CONTEXT, FriendsEvent, FriendsPage};

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::waves::Wave;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{Status, UserId};
use yapp_protocol::friends::FriendsResponse;
use yapp_protocol::http::UserDto;

use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::person_menu::MenuPlace;
use crate::popover::pressed_at;
use crate::shell::{ModalKind, Shell};
use crate::status_sentence::Sentence;
use crate::theme::Theme;
use crate::ui::avatar::{self, AvatarSize};
use crate::ui::menu::ShowMenu;
use crate::ui::row::Row;
use crate::ui::section_label::{heading_button, section_label};

/// The most online friends the sidebar lists; the rest are on the Friends page.
pub(crate) const SIDEBAR_ONLINE: usize = 8;

/// Whether someone shown as `status` counts as online (around, even if idle or busy).
pub(crate) fn is_online(status: Status) -> bool {
    matches!(status, Status::Online | Status::Idle | Status::DoNotDisturb)
}

/// No friends and no requests, as before anything is known.
pub(crate) fn no_lists() -> FriendsResponse {
    FriendsResponse {
        friends: Vec::new(),
        incoming: Vec::new(),
        outgoing: Vec::new(),
    }
}

/// Whether `lists` hold nobody: no friends and no requests either way.
pub(crate) fn nobody(lists: &FriendsResponse) -> bool {
    lists.friends.is_empty() && lists.incoming.is_empty() && lists.outgoing.is_empty()
}

/// Whether to show friends at all: on a server with them, or, before this run has
/// connected, when the cache holds lists (a server without friends empties them).
pub(crate) fn shown(server_has_friends: bool, lists: &FriendsResponse) -> bool {
    server_has_friends || !nobody(lists)
}

/// Whether friends are offered by `client`: [`shown`], from what it holds.
pub(crate) fn offered(client: &ClientHandle) -> bool {
    client.server_has_friends() || !nobody(&client.friend_lists())
}

/// What a friends action says when it can't reach the server: before this run has
/// connected, client-core doesn't know yet that the server has friends.
pub(crate) const OFFLINE: &str = "You're offline. Try again once you're connected.";

/// Why a friends action failed, in words: offline, [`OFFLINE`], whatever client-core
/// said (it can't tell "not connected yet" from "no friends here" before connecting).
pub(crate) fn why(e: &ClientError, client: &ClientHandle) -> String {
    let online = client.connection() == ConnectionState::Online;
    match e {
        ClientError::ServerOutdated | ClientError::Network(_) if !online => OFFLINE.to_owned(),
        e => crate::errors::user_message(e, "the server"),
    }
}

/// How people are put in order: by the name shown, any case, then username.
pub(crate) fn by_name(a: &UserDto, b: &UserDto) -> std::cmp::Ordering {
    shown_name(a)
        .to_lowercase()
        .cmp(&shown_name(b).to_lowercase())
        .then_with(|| a.username.cmp(&b.username))
}

/// The friends the sidebar lists: those online, by name, at most [`SIDEBAR_ONLINE`].
/// Whoever waves at you (`waving`) comes first, and isn't left out.
pub(crate) fn sidebar_online(
    lists: &FriendsResponse,
    status_of: impl Fn(UserId) -> Status,
    waving: impl Fn(UserId) -> bool,
) -> Vec<UserDto> {
    let mut online: Vec<UserDto> = lists
        .friends
        .iter()
        .map(|f| &f.user)
        .filter(|u| is_online(status_of(u.id)) || waving(u.id))
        .cloned()
        .collect();
    online.sort_by(|a, b| {
        let first = waving(b.id).cmp(&waving(a.id));
        first.then_with(|| by_name(a, b))
    });
    online.truncate(SIDEBAR_ONLINE);
    online
}

/// What a screen reader says for a friend's sidebar row: "Mira, Idle, On a train".
pub(crate) fn friend_label(user: &UserDto, status: Status, sentence: Option<&str>) -> String {
    let mut label = format!("{}, {}", shown_name(user), crate::status::label(status));
    if let Some(sentence) = sentence {
        label.push_str(", ");
        label.push_str(sentence);
    }
    label
}

/// What a screen reader says for the row that opens the Friends page. Requests waiting
/// on you are counted on the Requests row, not here.
pub(crate) fn all_friends_label(total: usize) -> String {
    match total {
        0 => "Friends".to_owned(),
        n => format!("All friends, {n}"),
    }
}

/// A friend's sidebar row: `lead` is their picture with its status; `sentence`, their
/// status sentence with its end, trimmed after the name. The caller adds `.on_click`.
pub(crate) fn friend_row(
    ix: usize,
    user: &UserDto,
    lead: AnyElement,
    status: Status,
    sentence: Option<&str>,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let mut row = Row::new(
        ("friend", ix),
        SharedString::from(shown_name(user).to_owned()),
    )
    .lead(lead);
    if let Some(sentence) = sentence {
        row = row.after_label(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(sentence.to_owned()),
        );
    }
    row.build(t)
        .role(Role::Button)
        .aria_label(SharedString::from(friend_label(user, status, sentence)))
        .debug_selector(move || format!("sidebar-friend-{ix}"))
}

/// The quiet row under the online friends that opens the Friends page: "All friends ·
/// 42". `open`: the page is showing.
pub(crate) fn all_friends_row(total: usize, open: bool, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    let words = match total {
        0 => "Friends".to_owned(),
        n => format!("All friends · {n}"),
    };
    Row::new("open-friends", words)
        .lead(icon(
            Icon::Members,
            t.layout.icon,
            if open { c.text } else { c.muted },
        ))
        .selected(open)
        .build(t)
        .role(Role::Button)
        .aria_label(SharedString::from(all_friends_label(total)))
        .debug_selector(|| "open-friends".to_owned())
}

/// The Friends page while it's open, and the shell's ear on it.
pub(crate) struct OpenFriends {
    pub(crate) page: Entity<FriendsPage>,
    _sub: Subscription,
}

impl Shell {
    /// Whether the Friends page has the main area.
    pub(crate) fn friends_open(&self) -> bool {
        self.friends.is_some()
    }

    /// Whether a page (For you, Friends, message requests, or your settings) covers the open
    /// channel: it isn't on screen, read or marked read meanwhile.
    pub(crate) fn page_open(&self) -> bool {
        self.activity_open()
            || self.requests_open()
            || self.friends_open()
            || self.events_open()
            || self.docs_open()
            || self.caught_up()
            || self.settings_page().is_some()
    }

    /// Put away whichever page covers the channel (choosing a channel does).
    pub(crate) fn close_pages(&mut self, cx: &mut Context<Self>) {
        self.put_settings_away(cx);
        self.close_requests();
        self.friends = None;
        self.close_activity();
        self.close_events();
        self.close_docs(cx);
        self.close_caught_up();
    }

    /// The lists (may) have changed, or whether this server has friends: read them again
    /// and tell the open page. On a server without them the page closes.
    pub(crate) fn friends_changed(&mut self, cx: &mut Context<Self>) {
        let (has, lists) = (self.client.server_has_friends(), self.client.friend_lists());
        self.show_friends(has, lists, cx);
    }

    /// Show `lists`, from a server that has friends or not (`has`).
    pub(crate) fn show_friends(
        &mut self,
        has: bool,
        lists: FriendsResponse,
        cx: &mut Context<Self>,
    ) {
        self.friend_lists = lists;
        self.friends_shown = shown(has, &self.friend_lists);
        // Friend requests waiting on you are answered there.
        if let Some(open) = &self.requests {
            open.page.update(cx, |p, cx| p.refresh(cx));
        }
        if !self.friends_shown {
            self.friends = None;
            return;
        }
        if let Some(open) = &self.friends {
            let (lists, rooms) = (self.friend_lists.clone(), self.friends_in_rooms());
            open.page.update(cx, |p, cx| {
                p.set_lists(lists, cx);
                p.set_rooms(rooms, cx);
            });
        }
    }

    /// Show the Friends page in the main area.
    pub(crate) fn open_friends(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.chose();
        cx.notify();
        if self.friends.is_some() || !self.friends_shown {
            return;
        }
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let (lists, rooms) = (self.friend_lists.clone(), self.friends_in_rooms());
        let waiting = self.requests_waiting();
        let page = cx.new(|cx| {
            let mut page = FriendsPage::new(rt, client, theme, lists, cx);
            page.set_rooms(rooms, cx);
            page.set_message_requests(waiting, cx);
            page
        });
        let sub = cx.subscribe_in(&page, window, |this, _, event, window, cx| match event {
            FriendsEvent::Message(user) => this.message_friend(*user, cx),
            FriendsEvent::AddFriend => this.add_friend(window, cx),
            FriendsEvent::OpenRequests { keys } => {
                this.open_requests(window, cx);
                let page = this.requests.as_ref().map(|open| open.page.clone());
                if let Some(page) = page.filter(|_| *keys) {
                    page.update(cx, |page, cx| page.keys_to_tabs(window, cx));
                }
            }
            FriendsEvent::PersonMenu(user, at) => {
                this.open_person_menu_at(user.clone(), *at, window, cx)
            }
            FriendsEvent::More(user, at, click) => {
                let pressed = pressed_at(click);
                this.person_clicked(user.clone(), MenuPlace::Window, *at, pressed, window, cx)
            }
            FriendsEvent::Join(room) => this.join_voice(*room, cx),
            FriendsEvent::Wave(user) => this.wave_at(*user, cx),
        });
        // The requests page gives way.
        self.close_menus();
        self.close_requests();
        self.close_activity();
        self.close_events();
        self.close_docs(cx);
        self.close_caught_up();
        window.focus(&page.focus_handle(cx), cx);
        self.friends = Some(OpenFriends { page, _sub: sub });
        cx.notify();
    }

    /// Show the Friends page on `tab`, from the requests; with the keys on its tabs, if `keys`.
    pub(crate) fn open_friends_on(
        &mut self,
        tab: top::Tab,
        keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_friends(window, cx);
        if let Some(open) = &self.friends {
            (open.page).update(cx, |page, cx| page.show_tab(tab, keys, window, cx));
        }
    }

    /// Open your conversation with the friend `user`: the one in the sidebar if there
    /// is one (offline too), else ask the server to open or start it.
    pub(crate) fn message_friend(&mut self, user: UserId, cx: &mut Context<Self>) {
        let existing = self
            .directs
            .iter()
            .find(|d| matches!(d.others.as_slice(), [one] if one.id == user))
            .map(|d| d.id);
        match existing {
            Some(channel) => self.go_and_read(channel, cx),
            None => self.open_conversation_with(user, cx),
        }
    }

    /// The Add friend dialog.
    pub(crate) fn add_friend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| AddFriendDialog::new(rt, client, theme, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| match event {
            AddFriendEvent::Dismiss => this.close_modal(window, cx),
            // Open, it says the answer itself.
            AddFriendEvent::Answered(_) => {}
        });
        self.open_modal(ModalKind::AddFriend, dialog, sub, window, cx);
    }

    /// The modal is closing: if it's Add friend with a send on its way, keep the dialog
    /// until the answer comes, and say it as a toast then, so it isn't lost.
    pub(crate) fn keep_add_friend_answer(
        &mut self,
        dialog: Entity<AddFriendDialog>,
        cx: &mut Context<Self>,
    ) {
        if !dialog.read(cx).busy {
            return;
        }
        let sub = cx.subscribe(&dialog, |this, _, event, cx| {
            if let AddFriendEvent::Answered(said) = event {
                this.show_toast(said.words().to_owned(), None, cx);
                this.add_friend_sending = None;
            }
        });
        self.add_friend_sending = Some((dialog, sub));
    }

    /// Give the keys back to the page covering the channel, if one is open. Says whether
    /// one was.
    pub(crate) fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(page) = self.events_page() {
            window.focus(&page.focus_handle(cx), cx);
            return true;
        }
        if let Some(page) = self.docs_page() {
            window.focus(&page.focus_handle(cx), cx);
            return true;
        }
        if let Some(list) = self.list_that_had_the_keys() {
            window.focus(&list.focus_handle(cx), cx);
            return true;
        }
        let scope = match (self.activity_page(), &self.friends, &self.requests) {
            (Some(page), ..) => page.focus_handle(cx),
            (None, Some(open), _) => open.page.focus_handle(cx),
            (None, None, Some(open)) => open.page.focus_handle(cx),
            (None, None, None) => return false,
        };
        window.focus(&scope, cx);
        true
    }

    /// Redraw the open page in `theme`.
    pub(crate) fn retheme_friends(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.friends {
            let theme = self.theme;
            open.page.update(cx, |p, cx| p.set_theme(theme, cx));
        }
    }

    /// Wave back, at the end of the sidebar row of whoever waves at you.
    fn render_wave_back(&self, ix: usize, user: &UserDto, cx: &mut Context<Self>) -> Stateful<Div> {
        let (t, id) = (&self.theme, user.id);
        let word = up_for::wave_word(Wave::Theirs);
        crate::ui::button::secondary_button(("wave-back", ix), word, t)
            .aria_label(SharedString::from(up_for::wave_label(
                Wave::Theirs,
                shown_name(user),
            )))
            .debug_selector(move || format!("wave-back-{ix}"))
            .flex_none()
            .ml_auto()
            .px(Theme::space(2))
            .py(px(0.0))
            .text_size(px(t.size.small))
            .on_click(cx.listener(move |this, _, _, cx| {
                // Not also a click on the row around it.
                cx.stop_propagation();
                this.wave_at(id, cx)
            }))
    }

    /// The friends with a row in the sidebar.
    pub(crate) fn friends_in_sidebar(&self) -> Vec<UserDto> {
        if !self.friends_shown || self.fixture {
            return Vec::new();
        }
        sidebar_online(
            &self.friend_lists,
            |u| self.client.status_of(u),
            |u| self.client.wave_with(u) == Wave::Theirs,
        )
    }

    /// The sidebar's Friends group: its heading with Add, the friends online, and the
    /// row to the page. Nothing on a server without friends.
    pub(crate) fn render_sidebar_friends(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.friends_shown || self.fixture {
            return None;
        }
        let t = self.theme;
        let ring = t.colors.sidebar;
        let online = self.friends_in_sidebar();
        let now = OffsetDateTime::now_utc();
        let mut ends = Vec::new();
        let rows: Vec<AnyElement> = online
            .iter()
            .enumerate()
            .map(|(i, user)| {
                let size = AvatarSize::Row;
                let status = self.client.status_of(user.id);
                let sentence = self.client.status_text_of(user.id);
                ends.extend(sentence.as_ref().and_then(|s| s.clear_at));
                let sentence = sentence.map(|s| Sentence::line_of(&s, now));
                let picture = self.render_avatar(user, size.px(), cx);
                let lead = avatar::with_status(picture, size, status, ring, &t);
                let (id, place) = (user.id, MenuPlace::Friend(user.id));
                let (for_press, for_keys) = (user.clone(), user.clone());
                let row = friend_row(i, user, lead, status, sentence.as_deref(), &t);
                row.when(self.client.wave_with(id) == Wave::Theirs, |row| {
                    row.child(self.render_wave_back(i, user, cx))
                })
                .on_click(cx.listener(move |this, press, window, cx| {
                    this.go_and_write_unless_keyed(press, window, cx, move |this, cx| {
                        this.message_friend(id, cx)
                    })
                }))
                // Their menu, as on the row of your conversation with them.
                .relative()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press, window, cx| {
                        cx.stop_propagation();
                        this.person_right_clicked(for_press.clone(), place, press, window, cx)
                    }),
                )
                .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                    this.person_keyed(for_keys.clone(), place, window, cx)
                }))
                .children(self.render_person_menu(place, cx))
                .into_any_element()
            })
            .collect();
        self.friends_sentences_end
            .follow(ends.into_iter().min(), cx);
        let total = self.friend_lists.friends.len();
        Some(
            div()
                .id("friends")
                .role(Role::Group)
                .aria_label("Friends")
                .pb(Theme::space(2))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    section_label("Friends", &t)
                        .debug_selector(|| "heading-Friends".to_owned())
                        .px(Theme::space(2))
                        .py(px(4.0))
                        .child(
                            heading_button("add-friend", Icon::AddFriend, "Add friend", &t)
                                .debug_selector(|| "add-friend".to_owned())
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_friend(window, cx)),
                                ),
                        ),
                )
                .children(rows)
                .child(
                    all_friends_row(total, self.friends_open(), &t)
                        .on_click(cx.listener(|this, _, window, cx| this.open_friends(window, cx))),
                ),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;

    use gpui::{IntoElement, Render, TestAppContext, VisualTestContext};
    use time::OffsetDateTime;
    use yapp_domain::FriendRequestId;
    use yapp_protocol::friends::{FriendDto, IncomingFriendRequestDto, OutgoingFriendRequestDto};

    use super::*;
    use crate::a11y_tree;

    pub(crate) fn person(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    pub(crate) fn lists(friends: &[&UserDto]) -> FriendsResponse {
        FriendsResponse {
            friends: friends
                .iter()
                .map(|u| FriendDto {
                    user: (*u).clone(),
                    since: OffsetDateTime::UNIX_EPOCH,
                })
                .collect(),
            incoming: Vec::new(),
            outgoing: Vec::new(),
        }
    }

    pub(crate) fn incoming(user: &UserDto) -> IncomingFriendRequestDto {
        IncomingFriendRequestDto {
            user: user.clone(),
            sent_at: OffsetDateTime::now_utc(),
        }
    }

    /// A request you sent to `username`, with who they are only if `known`.
    pub(crate) fn outgoing(username: &str, known: Option<&UserDto>) -> OutgoingFriendRequestDto {
        OutgoingFriendRequestDto {
            id: FriendRequestId::new(),
            username: username.into(),
            user_id: known.map(|u| u.id),
            user: known.cloned(),
            sent_at: OffsetDateTime::now_utc(),
        }
    }

    #[test]
    fn the_sidebar_lists_only_friends_online_by_name_and_at_most_eight() {
        let people: Vec<UserDto> = (0..12).map(|i| person(&format!("P{i:02}"))).collect();
        let refs: Vec<&UserDto> = people.iter().collect();
        let all = lists(&refs);
        // Even ones are around (online, idle or busy); odd ones are offline or unknown.
        let statuses: HashMap<UserId, Status> = people
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let s = match i % 4 {
                    0 => Status::Online,
                    2 if i < 6 => Status::Idle,
                    2 => Status::DoNotDisturb,
                    1 => Status::Offline,
                    _ => Status::Unknown,
                };
                (p.id, s)
            })
            .collect();
        let shown = sidebar_online(&all, |u| statuses[&u], |_| false);
        let names: Vec<&str> = shown.iter().map(|u| u.display_name.as_str()).collect();
        assert_eq!(names, ["P00", "P02", "P04", "P06", "P08", "P10"]);

        // Everyone online: the first eight by name, whatever order the server sent.
        let mut reversed = all.clone();
        reversed.friends.reverse();
        let shown = sidebar_online(&reversed, |_| Status::Online, |_| false);
        assert_eq!(shown.len(), SIDEBAR_ONLINE);
        assert_eq!(shown[0].display_name, "P00");
        assert_eq!(shown[7].display_name, "P07");
    }

    #[test]
    fn friends_show_on_a_server_with_them_or_from_the_cache_before_connecting() {
        let mira = person("Mira");
        assert!(shown(true, &lists(&[])), "the server has them");
        assert!(!shown(false, &lists(&[])), "no server said, nothing kept");
        assert!(shown(false, &lists(&[&mira])), "kept from last time");
        let mut asked = lists(&[]);
        asked.outgoing.push(outgoing("mira", None));
        assert!(shown(false, &asked));
    }

    #[test]
    fn the_page_row_says_how_many() {
        assert_eq!(all_friends_label(0), "Friends");
        assert_eq!(all_friends_label(42), "All friends, 42");
        let mira = person("Mira");
        assert_eq!(
            friend_label(&mira, Status::Idle, Some("On a train")),
            "Mira, Idle, On a train"
        );
    }

    /// The sidebar group as the shell draws it, from lists and statuses.
    struct Sidebar {
        lists: FriendsResponse,
        statuses: HashMap<UserId, Status>,
        server_has_friends: bool,
    }

    impl Render for Sidebar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            if !shown(self.server_has_friends, &self.lists) {
                return div();
            }
            let status_of = |u: UserId| self.statuses.get(&u).copied().unwrap_or_default();
            let rows: Vec<AnyElement> = sidebar_online(&self.lists, status_of, |_| false)
                .iter()
                .enumerate()
                .map(|(i, u)| {
                    let lead = crate::avatar::avatar(u, None, AvatarSize::Row.px());
                    friend_row(i, u, lead, status_of(u.id), None, &t)
                        .on_click(|_, _, _| {})
                        .into_any_element()
                })
                .collect();
            div()
                .children(rows)
                .child(all_friends_row(self.lists.friends.len(), false, &t).on_click(|_, _, _| {}))
        }
    }

    fn sidebar(
        cx: &mut TestAppContext,
        lists: FriendsResponse,
        statuses: HashMap<UserId, Status>,
        server_has_friends: bool,
    ) -> &mut VisualTestContext {
        let (_, cx) = cx.add_window_view(move |_, _| Sidebar {
            lists,
            statuses,
            server_has_friends,
        });
        cx
    }

    #[gpui::test]
    fn the_sidebar_shows_eight_friends_online_and_the_row_to_all(cx: &mut TestAppContext) {
        let people: Vec<UserDto> = (0..10).map(|i| person(&format!("F{i}"))).collect();
        let refs: Vec<&UserDto> = people.iter().collect();
        let mut all = lists(&refs);
        all.incoming.push(incoming(&person("Ida")));
        let mut statuses: HashMap<UserId, Status> =
            people.iter().map(|p| (p.id, Status::Online)).collect();
        statuses.insert(people[0].id, Status::Offline);
        let cx = sidebar(cx, all, statuses, true);
        let tree = a11y_tree::tree(cx);
        let friends: Vec<&str> = tree
            .with_role("Button")
            .iter()
            .filter_map(|n| n.label.as_deref())
            .filter(|l| l.starts_with('F'))
            .collect();
        assert_eq!(friends.len(), SIDEBAR_ONLINE, "{friends:?}");
        assert!(
            !friends.iter().any(|l| l.starts_with("F0,")),
            "F0 is offline"
        );
        assert_eq!(friends[0], "F1, Online");
        // Ida's request counts on the Requests row, not here.
        let row = tree.labelled("All friends, 10");
        assert!(row.accepts("Click"));
    }

    #[gpui::test]
    fn without_friends_on_the_server_the_sidebar_shows_none(cx: &mut TestAppContext) {
        let cx = sidebar(cx, lists(&[]), HashMap::new(), false);
        let tree = a11y_tree::tree(cx);
        assert!(
            !tree.nodes.iter().any(|n| n
                .label
                .as_deref()
                .is_some_and(|l| l.contains("Friends") || l.contains("friends"))),
            "nothing about friends"
        );
    }
}
