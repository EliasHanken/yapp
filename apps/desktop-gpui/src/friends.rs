//! Friends (`friends.v1`, docs/plans/2026-12-20-friends.md, slices 3 and 4): the Friends page
//! ([`page`]), which a row of your place opens (`your_place.rs`); the **Add friend** dialog ([`add`]), by exact username; and friendship from a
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
pub(crate) use up_for::wave_word;

use gpui::{AppContext as _, Context, Entity, Focusable as _, Subscription, Window};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{Status, UserId};
use yapp_protocol::friends::FriendsResponse;
use yapp_protocol::http::UserDto;

use crate::blocking::shown_name;
use crate::person_menu::MenuPlace;
use crate::popover::pressed_at;
use crate::shell::{ModalKind, Shell};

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
}

#[cfg(test)]
pub(crate) mod tests {

    use time::OffsetDateTime;
    use yapp_domain::FriendRequestId;
    use yapp_protocol::friends::{FriendDto, IncomingFriendRequestDto, OutgoingFriendRequestDto};

    use super::*;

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
    fn friends_show_on_a_server_with_them_or_from_the_cache_before_connecting() {
        let mira = person("Mira");
        assert!(shown(true, &lists(&[])), "the server has them");
        assert!(!shown(false, &lists(&[])), "no server said, nothing kept");
        assert!(shown(false, &lists(&[&mira])), "kept from last time");
        let mut asked = lists(&[]);
        asked.outgoing.push(outgoing("mira", None));
        assert!(shown(false, &asked));
    }
}
