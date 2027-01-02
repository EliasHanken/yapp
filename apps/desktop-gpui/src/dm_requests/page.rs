//! The requests page, the one place for people who want in: on a server with friends,
//! **Friend requests** first ([`super::friend_rows`]: Accept · Decline · ⋯ with Block
//! and Report), then **Message requests**: the conversations waiting on you (the people,
//! the newest message, when, and Accept · Ignore · Block), and one of them read-only,
//! with a bar in place of the composer saying who wants to message you and the same
//! three answers. Then **Sent**, the friend requests you sent ([`super::sent_rows`]). Each
//! section shows only while someone is in it. With friends it's the last tab of the Friends
//! page, and has its top ([`crate::friends::top`]). Files and links in a
//! request don't open until it's accepted (the server keeps its files closed anyway):
//! nothing unsolicited comes to you by a click.

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, container_query, div,
    prelude::FluentBuilder as _, px, relative,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientHandle, format};
use yapp_domain::{ChannelId, FriendRequestId, Seq, UserId};
use yapp_protocol::dm_requests::DmRequestDto;
use yapp_protocol::friends::{IncomingFriendRequestDto, OutgoingFriendRequestDto};
use yapp_protocol::http::{MessageDto, UserDto};

use super::friend_rows::FriendAnswer;
use super::keys::{self, Place};
use super::{asking, block_target, names, others, preview_line};
use crate::avatar::{self, ProfileImages};
use crate::blocking::shown_name;
use crate::call_in_view::{beside_call, redraw_after_this};
use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::friends::FriendAction;
use crate::friends::top::{self, Counts, Fit, Tab};
use crate::icons::{Icon, icon};
use crate::message_list::now_ms;
use crate::remote::Remote;
use crate::report_sheet::ReportSubject;
use crate::selectable_text::SelectableText;
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::avatar::AvatarSize;
use crate::ui::button;
use crate::ui::empty_state::{empty_state, moves_row, not_connected};
use crate::ui::focus::reachable;
use crate::ui::in_view::{follow, in_view};
use crate::ui::keys_to::KeysTo;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::menu::ContextMenu;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::ui::tabs::Tabs;
use crate::ui::way_back::{self, back_button, out_of};

/// A picture beside a message or a request, in points.
pub(super) const PICTURE: f32 = AvatarSize::Message.px();

/// What the page tells the shell.
pub(crate) enum RequestsEvent {
    /// You accepted this conversation: it's one of yours now.
    Accepted(ChannelId),
    /// Ask this before doing it (blocking).
    Confirm(Confirmation),
    /// Open the report sheet for this (Report… on a friend request).
    Report(ReportSubject),
    /// Change who can write to you or ask to be friends.
    ChooseWho,
    /// Open the Add friend dialog.
    AddFriend,
    /// Go to this tab of the Friends page, which keeps the keys if they were on the tabs.
    Friends { tab: Tab, keys: bool },
    /// An answer didn't go through, and why: the page says it while it's open.
    Failed(String),
    /// You accepted or declined this person's friend request: For you may list it still.
    Answered(UserDto, FriendAction),
}

impl EventEmitter<RequestsEvent> for RequestsPage {}

/// One of the three answers to a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Accept,
    Ignore,
    Block,
}

impl Answer {
    const ALL: [Answer; 3] = [Answer::Accept, Answer::Ignore, Answer::Block];

    fn label(self) -> &'static str {
        match self {
            Answer::Accept => "Accept",
            Answer::Ignore => "Ignore",
            Answer::Block => "Block",
        }
    }

    /// The name of its button for `r`: each request has one.
    fn spoken(self, r: &DmRequestDto, me: UserId) -> String {
        match (self, block_target(r, me)) {
            (Answer::Block, Some(user)) => format!("Block {}", shown_name(user)),
            _ => format!("{} the request from {}", self.label(), names(r, me)),
        }
    }

    /// What didn't happen, before the reason.
    fn failed(self) -> &'static str {
        match self {
            Answer::Accept => "Couldn't accept it",
            Answer::Ignore => "Couldn't ignore it",
            Answer::Block => "Couldn't block them",
        }
    }
}

/// `new`, with the one of `old` that `keep` says still in its place, if it's gone.
fn keeping<T: Clone>(old: &[T], mut new: Vec<T>, keep: impl Fn(&T) -> bool) -> Vec<T> {
    if let Some(at) = old.iter().position(&keep)
        && !new.iter().any(&keep)
    {
        new.insert(at.min(new.len()), old[at].clone());
    }
    new
}

/// The request being read.
struct Reading {
    id: ChannelId,
    /// Opened from the list, which the back key goes to then.
    from_the_list: bool,
    /// Its newest message when its messages were fetched: a newer one fetches again.
    seq: Seq,
    messages: Remote<Vec<MessageDto>>,
}

pub struct RequestsPage {
    pub(super) theme: Theme,
    pub(super) rt: crate::job::Jobs,
    pub(super) client: ClientHandle,
    pub(super) tz: TimeZone,
    /// As client-core last held them, newest first.
    pub(super) requests: Vec<DmRequestDto>,
    /// The friend requests waiting on you, as client-core last held them, newest first.
    pub(super) friend_requests: Vec<IncomingFriendRequestDto>,
    /// The friend requests you sent, as client-core last held them.
    pub(super) sent: Vec<OutgoingFriendRequestDto>,
    /// Your friends, to count on the other tabs.
    friends: Vec<UserId>,
    tabs: Tabs,
    /// Whether friends are offered (a server with them, or lists kept from one): the
    /// page is "Requests", in sections, rather than message requests alone.
    pub(super) friends_offered: bool,
    reading: Option<Reading>,
    /// The request an answer is on its way for, and which: its buttons wait.
    pub(super) answering: Option<(ChannelId, Answer)>,
    /// The friend request an answer is on its way for: every answer waits.
    pub(super) friend_answering: Option<(UserId, FriendAnswer)>,
    /// The request you sent that's being cancelled: the answers wait for that too.
    pub(super) cancelling: Option<FriendRequestId>,
    /// A friend request's ⋯ menu.
    pub(super) friend_menu: ContextMenu<UserDto>,
    /// Why the last answer didn't go through.
    pub(super) error: Option<String>,
    images: ProfileImages,
    /// Whether your call's picture is beside it.
    beside_call: bool,
    scroll: ScrollHandle,
    /// Where their list is scrolled to.
    list_scroll: ScrollHandle,
    pub(super) focus: FocusHandle,
    /// The message requests' rows as last listed, for the keys to go to.
    pub(super) rows: Vec<(ChannelId, FocusHandle)>,
    /// Where the keys go once the page is drawn anew.
    pub(super) keys_to: Option<KeysTo<Place>>,
    load: Option<Task<()>>,
}

impl RequestsPage {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = RequestsPage {
            theme,
            beside_call: false,
            rt,
            client,
            tz: TimeZone::system(),
            requests: Vec::new(),
            friend_requests: Vec::new(),
            sent: Vec::new(),
            friends: Vec::new(),
            tabs: Tabs::new(cx),
            friends_offered: false,
            reading: None,
            answering: None,
            friend_answering: None,
            cancelling: None,
            friend_menu: ContextMenu::new(cx),
            error: None,
            rows: Vec::new(),
            keys_to: None,
            images: ProfileImages::default(),
            scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            load: None,
        };
        page.refresh(cx);
        page
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Read the requests from client-core again. The one being read goes back to the
    /// list once it's gone (answered on another device, or its sender blocked); a new
    /// message in it fetches its messages again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // The one being answered stays until the answer is there: its buttons may have the
        // keys, and the server's new list is heard first.
        let answering = self.answering.map(|(id, _)| id);
        let requests = self.client.dm_requests();
        self.requests = keeping(&self.requests, requests, |r| Some(r.id) == answering);
        let answering = self.friend_answering.map(|(id, _)| id);
        let lists = self.client.friend_lists();
        self.friend_requests = keeping(&self.friend_requests, lists.incoming, |r| {
            Some(r.user.id) == answering
        });
        let cancelling = self.cancelling;
        self.sent = keeping(&self.sent, lists.outgoing, |r| Some(r.id) == cancelling);
        self.friends = lists.friends.iter().map(|friend| friend.user.id).collect();
        self.friends_offered = crate::friends::offered(&self.client);
        // A menu for a request that's gone (answered elsewhere) goes with it.
        let asking = |id| self.friend_requests.iter().any(|r| r.user.id == id);
        if self.friend_menu.target().is_some_and(|u| !asking(u.id)) {
            self.friend_menu.dismiss();
        }
        self.fetch_pictures(cx);
        if let Some(reading) = &self.reading {
            match self.requests.iter().find(|r| r.id == reading.id) {
                None => {
                    let place = Place::At(self.place_of(reading.id));
                    self.keys_to = Some(KeysTo::place(place).if_there());
                    self.reading = None;
                }
                Some(r) if r.latest_seq != reading.seq => {
                    let from_the_list = reading.from_the_list;
                    self.open(r.id, from_the_list, cx)
                }
                _ => {}
            }
        }
        cx.notify();
    }

    /// Whether one is being read, rather than their list.
    pub(super) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    pub(super) fn opened_from_the_list(&self) -> bool {
        self.reading.as_ref().is_some_and(|r| r.from_the_list)
    }

    /// Back to the list, on the one that was open.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(reading) = self.reading.take() {
            self.keys_to = Some(KeysTo::place(Place::Row(reading.id)));
        }
        self.load = None;
        self.error = None;
        cx.notify();
    }

    fn request(&self, id: ChannelId) -> Option<&DmRequestDto> {
        self.requests.iter().find(|r| r.id == id)
    }

    /// Whether an answer (to any request) is on its way: the answers wait.
    pub(super) fn busy(&self) -> bool {
        self.answering.is_some() || self.friend_answering.is_some() || self.cancelling.is_some()
    }

    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let mut ids: std::collections::HashSet<_> = self
            .requests
            .iter()
            .flat_map(|r| r.members.iter().filter_map(|u| u.avatar))
            .chain(self.friend_requests.iter().filter_map(|r| r.user.avatar))
            .chain(self.sent.iter().filter_map(|r| r.user.as_ref()?.avatar))
            .collect();
        if let Some(Reading {
            messages: Remote::Loaded(list),
            ..
        }) = &self.reading
        {
            ids.extend(list.iter().filter_map(|m| m.author.avatar));
        }
        for id in ids {
            self.images
                .picture(id, PICTURE, &self.client, &self.rt, cx, |p| &mut p.images);
        }
    }

    /// Read the request `id`, opened from the list or from elsewhere: fetch its newest
    /// messages.
    pub(crate) fn open(&mut self, id: ChannelId, from_the_list: bool, cx: &mut Context<Self>) {
        let Some(seq) = self.request(id).map(|r| r.latest_seq) else {
            return;
        };
        let same = self.reading.as_ref().is_some_and(|r| r.id == id);
        if !same {
            self.error = None;
            self.keys_to = Some(KeysTo::page());
        }
        // A refetch keeps what's shown until the newer messages are in.
        let messages = match self.reading.take() {
            Some(r) if same => r.messages,
            _ => Remote::Loading,
        };
        self.reading = Some(Reading {
            id,
            from_the_list,
            seq,
            messages,
        });
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.dm_request_messages(id).await });
        self.load = Some(cx.spawn(async move |this, cx| {
            let messages = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                let Some(reading) = this.reading.as_mut().filter(|r| r.id == id) else {
                    return;
                };
                reading.messages = messages;
                this.fetch_pictures(cx);
                this.scroll.scroll_to_bottom();
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Answer the request `id`. Block asks first.
    pub(super) fn answer(&mut self, id: ChannelId, answer: Answer, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        match answer {
            Answer::Accept | Answer::Ignore => self.send_answer(id, answer, None, cx),
            Answer::Block => {
                let me = self.client.user_id();
                let Some(user) = self.request(id).and_then(|r| block_target(r, me)).cloned() else {
                    return;
                };
                let ask = asks::block(shown_name(&user));
                let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
                    this.send_answer(id, Answer::Block, Some(user.id), cx)
                });
                cx.emit(RequestsEvent::Confirm(confirmation));
            }
        }
    }

    /// Tell the server: accept or ignore `id`, or block `blocking` (which ignores their
    /// requests on the server).
    fn send_answer(
        &mut self,
        id: ChannelId,
        answer: Answer,
        blocking: Option<UserId>,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        self.answering = Some((id, answer));
        self.error = None;
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match (answer, blocking) {
                (Answer::Accept, _) => client.accept_dm_request(id).await,
                (Answer::Ignore, _) => client.ignore_dm_request(id).await,
                (Answer::Block, Some(user)) => client.block(user).await,
                (Answer::Block, None) => Ok(()),
            }
        });
        // It's told how that went even if it's been left meanwhile.
        let page = cx.entity();
        cx.spawn(async move |_, cx| {
            let done = job.await;
            let done = match done {
                Ok(done) => done.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            page.update(cx, |page, cx| page.answered(id, answer, done, cx));
        })
        .detach();
        cx.notify();
    }

    /// `answer` to the request `id` came back: done, or why not.
    pub(super) fn answered(
        &mut self,
        id: ChannelId,
        answer: Answer,
        done: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.answering = None;
        match done {
            Err(why) => self.failed(format!("{}: {why}", answer.failed()), cx),
            Ok(()) if answer == Answer::Accept => cx.emit(RequestsEvent::Accepted(id)),
            // Ignored or blocked: back to what's left.
            Ok(()) => {
                if self.reading.as_ref().is_some_and(|r| r.id == id) {
                    let place = Place::At(self.place_of(id));
                    self.keys_to = Some(KeysTo::place(place).if_there());
                    self.reading = None;
                }
                self.refresh(cx);
            }
        }
        cx.notify();
    }

    /// An answer didn't go through: said here, or by the shell once you've left the page.
    pub(super) fn failed(&mut self, why: String, cx: &mut Context<Self>) {
        cx.emit(RequestsEvent::Failed(why.clone()));
        self.error = Some(why);
    }

    pub(super) fn picture(&self, user: &UserDto) -> AnyElement {
        let ready = user
            .avatar
            .and_then(|id| self.images.ready_picture(id, PICTURE));
        avatar::avatar(user, ready, PICTURE)
    }

    /// Accept · Ignore · Block for `r`; `place` tells the list's buttons from the bar's.
    fn answers(&self, r: &DmRequestDto, place: &'static str, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let (id, me) = (r.id, self.client.user_id());
        let waiting = self.busy();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .children(Answer::ALL.map(|answer| {
                let name = format!("{place}-{}", answer.label().to_lowercase());
                // Its own, so the keys never end up on another request's.
                let key = SharedString::from(format!("{name}-{id}"));
                let button = match answer {
                    Answer::Accept => button::primary_button(key, "Accept", !waiting, &t),
                    Answer::Ignore => button::secondary_button(key, "Ignore", &t),
                    Answer::Block => button::danger_button(key, "Block", &t),
                };
                button
                    .aria_label(SharedString::from(answer.spoken(r, me)))
                    .debug_selector(move || name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Not also a click on the request around it.
                        cx.stop_propagation();
                        this.answer(id, answer, cx)
                    }))
            }))
    }

    /// Give the tabs the keys.
    pub(crate) fn keys_to_tabs(&self, window: &mut Window, cx: &mut App) {
        self.tabs.enter(window, cx);
    }

    /// Whether it's showing as a tab of the Friends page.
    fn is_tab(&self) -> bool {
        self.friends_offered && self.reading.is_none()
    }

    fn render_tabs(&self, fit: Fit, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let online = |user: &&UserId| crate::friends::is_online(self.client.status_of(**user));
        let connected = self.client.connection() == yapp_client_core::ConnectionState::Online;
        let counts = Counts {
            online: connected.then(|| self.friends.iter().filter(online).count()),
            all: self.friends.len(),
            requests: self.friend_requests.len() + self.requests.len(),
        };
        let page = cx.entity().downgrade();
        let go = move |tab, keys, _: &mut Window, cx: &mut App| {
            let _ = page.update(cx, |_, cx| match tab {
                Tab::Requests => {}
                tab => cx.emit(RequestsEvent::Friends { tab, keys }),
            });
        };
        let (on, t) = (Tab::Requests, &self.theme);
        let strip = top::strip(&self.tabs, on, counts, fit, window, t, go);
        top::bar(None, strip, fit).into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if self.is_tab() {
            let add = cx.listener(|_, _, _, cx| cx.emit(RequestsEvent::AddFriend));
            return top::header(&t, |button| button.on_click(add)).into_any_element();
        }
        let me = self.client.user_id();
        let reading = self
            .reading
            .as_ref()
            .and_then(|r| self.request(r.id))
            .map(|r| names(r, me));
        let title = reading.clone().unwrap_or_else(|| "Message requests".into());
        div()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .when(reading.is_some(), |d| {
                // From For you, the back key goes there.
                let key = self
                    .opened_from_the_list()
                    .then(|| crate::keys::BACK.here(cx));
                let back = back_button("requests-back", "Requests", key, &t);
                let go = cx.listener(|this, _, _, cx| this.back(cx));
                d.child(out_of(back, "Requests", go, &t))
                    .child(way_back::inside(&t))
            })
            .child(
                div()
                    .id("requests-title")
                    .role(Role::Heading)
                    .aria_label(SharedString::from(title.clone()))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .into_any_element()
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

    fn render_list(&self, fit: Fit, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let nobody = self.requests.is_empty() && self.friend_requests.is_empty();
        if nobody && self.sent.is_empty() {
            let then = "What waits for your answer shows here once you are.";
            if let Some(page) = not_connected(&self.client, then, &t) {
                return page.into_any_element();
            }
            let (title, detail) = match self.friends_offered {
                true => (
                    "No requests",
                    "When someone asks to be your friend, or someone new writes to you while \
                     you ask first, it waits here.",
                ),
                false => (
                    "No message requests",
                    "While you ask first, someone new who writes to you waits here until you \
                     accept.",
                ),
            };
            let who = button::secondary_button("requests-who", "Choose who can write to you", &t)
                .debug_selector(|| "requests-who".to_owned())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestsEvent::ChooseWho)));
            return empty_state(Icon::Message, title, Some(detail.into()), &t)
                .children(moves_row([who]))
                .id("requests-empty")
                .role(Role::Status)
                .aria_label(title)
                .into_any_element();
        }
        let me = self.client.user_id();
        let now = now_ms();
        let mut sections = Vec::new();
        if !self.friend_requests.is_empty() {
            let rows = self
                .friend_requests
                .iter()
                .enumerate()
                .map(|(i, r)| self.render_friend_request(i, r, now, cx))
                .collect();
            let title = format!("Friend requests · {}", self.friend_requests.len());
            sections.push(self.section("friend-requests", title, true, rows));
        }
        if !self.requests.is_empty() {
            let rows = self
                .requests
                .iter()
                .enumerate()
                .map(|(i, r)| self.render_request(i, r, me, now, cx))
                .collect();
            // With friends, one of two sections; without, the whole page.
            let title = match self.friends_offered {
                true => format!("Message requests · {}", self.requests.len()),
                false => "Message requests".to_owned(),
            };
            sections.push(self.section("message-requests", title, self.friends_offered, rows));
        }
        if !self.sent.is_empty() {
            let rows = (self.sent.iter().enumerate())
                .map(|(i, r)| self.render_sent(i, r, now, cx))
                .collect();
            let title = format!("Sent · {}", self.sent.len());
            sections.push(self.section("friends-outgoing", title, true, rows));
        }
        let inside = match self.friends_offered {
            true => fit.edges(div()).py(Theme::space(5)),
            false => div().p(Theme::space(3)),
        };
        let inside = inside.flex().flex_col().gap(Theme::space(4));
        div()
            .on_children_prepainted(follow(&self.list_scroll))
            .id("requests")
            .debug_selector(|| "requests".into())
            .flex_1()
            .min_h_0()
            .child(inside.children(sections))
            .scrolls_with(&self.list_scroll, &self.theme)
            .into_any_element()
    }

    /// A list of requests named `title` for a screen reader, with it as a heading too
    /// when `heading`.
    fn section(
        &self,
        id: &'static str,
        title: String,
        heading: bool,
        rows: Vec<AnyElement>,
    ) -> AnyElement {
        let t = self.theme;
        div()
            .id(id)
            .role(Role::List)
            .aria_label(SharedString::from(title.clone()))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .when(heading, |d| {
                d.child(section_label(title, &t).px(Theme::space(1)).py(px(2.0)))
            })
            .children((rows.into_iter().enumerate()).map(|(i, row)| in_view((id, i), row)))
            .into_any_element()
    }

    fn render_request(
        &self,
        ix: usize,
        r: &DmRequestDto,
        me: UserId,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let id = r.id;
        let who = names(r, me);
        let preview = preview_line(r, me);
        let sent = (r.latest.sent_at.unix_timestamp_nanos() / 1_000_000) as i64;
        let label = format!(
            "Request from {who}: {preview}, {}",
            ago_spoken(sent, now, &self.tz)
        );
        let pictures = others(r, me)
            .into_iter()
            .take(3)
            .map(|u| self.picture(u))
            .collect::<Vec<_>>();
        div()
            .id(SharedString::from(format!("request-{id}")))
            .role(Role::ListItem)
            .aria_label(SharedString::from(label))
            .debug_selector(move || format!("request-{ix}"))
            .map(reachable)
            .when_some(self.row(id), |d, row| d.track_focus(row))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .p(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .on_click(cx.listener(move |this, _, _, cx| this.open(id, true, cx)))
            .child(div().flex_none().flex().gap(px(2.0)).children(pictures))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(who),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.muted)
                                    .child(ago(sent, now, &self.tz)),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(c.soft)
                            .child(preview),
                    ),
            )
            .child(self.answers(r, "request-list", cx))
            .into_any_element()
    }

    fn render_reading(&self, reading: &Reading, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let messages = match &reading.messages {
            Remote::Loading => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c.muted)
                .child("Loading…")
                .into_any_element(),
            Remote::Failed(why) => load_failed(
                why.clone(),
                retry_button("request-retry", &t).on_click({
                    let (id, from) = (reading.id, reading.from_the_list);
                    cx.listener(move |this, _, _, cx| this.open(id, from, cx))
                }),
                &t,
            )
            .into_any_element(),
            Remote::Loaded(list) => self.render_messages(list),
        };
        let bar = self
            .request(reading.id)
            .map(|r| self.render_bar(r, cx).into_any_element());
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(messages)
            .children(bar)
            .into_any_element()
    }

    /// The request's messages, oldest first, read-only: an author's run of messages
    /// under one name.
    fn render_messages(&self, list: &[MessageDto]) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let now = now_ms();
        let me = self.client.username().to_owned();
        let shown: Vec<&MessageDto> = list.iter().filter(|m| !m.deleted).collect();
        let rows = shown.iter().enumerate().map(|(i, m)| {
            let head = i == 0 || shown[i - 1].author.id != m.author.id;
            let sent = (m.created_at.unix_timestamp_nanos() / 1_000_000) as i64;
            let name = shown_name(&m.author).to_owned();
            let when = ago(sent, now, &self.tz);
            let files = m.attachments.len();
            let carries = match (files, m.gif.is_some()) {
                (0, false) => None,
                (0, true) => Some("A GIF, shown once you accept".to_owned()),
                (1, _) => Some("A file, opened once you accept".to_owned()),
                (n, _) => Some(format!("{n} files, opened once you accept")),
            };
            let text = (!m.body.is_empty()).then(|| {
                let rendered = format::rendered(&m.body);
                let rich = crate::rich_text::RichColors::of(&t, c.text);
                let segments = rendered.segments.clone();
                let pills = crate::mention_pills::pills(&rendered.text, &me);
                let pills = crate::mention_pills::outside_links(pills, &segments);
                SelectableText::read_only(rendered.text, c.text)
                    .formatted(segments, rich)
                    .mentions(pills, &t)
            });
            let label = format!(
                "{name}, {when}: {}",
                match (&carries, m.body.is_empty()) {
                    (Some(what), true) => what.clone(),
                    _ => format::rendered(&m.body).text,
                }
            );
            div()
                .id(("request-message", i))
                .role(Role::ListItem)
                .aria_label(SharedString::from(label))
                .flex()
                .gap(Theme::space(3))
                .px(Theme::space(4))
                .pt(if head {
                    px(t.layout.message_group_gap)
                } else {
                    px(1.0)
                })
                .child(match head {
                    true => self.picture(&m.author),
                    false => div().flex_none().w(px(PICTURE)).into_any_element(),
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .when(head, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(Theme::space(2))
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                                    .child(
                                        div()
                                            .text_size(px(t.size.caption))
                                            .text_color(c.muted)
                                            .child(when),
                                    ),
                            )
                        })
                        .children(text.map(|text| {
                            div()
                                .text_size(px(t.size.body))
                                .line_height(relative(1.45))
                                .child(text)
                        }))
                        .children(carries.map(|what| {
                            div()
                                .flex()
                                .items_center()
                                .gap(Theme::space(1))
                                .text_size(px(t.size.small))
                                .text_color(c.muted)
                                .child(icon(Icon::File, 12.0, c.muted))
                                .child(what)
                        })),
                )
        });
        div()
            .id("request-messages")
            .role(Role::List)
            .aria_label("Messages")
            .flex_1()
            .min_h_0()
            .pb(Theme::space(3))
            .flex()
            .flex_col()
            .children(rows)
            .scrolls_with(&self.scroll, &self.theme)
            .into_any_element()
    }

    /// In place of the composer: who wants to message you, and the three answers.
    fn render_bar(&self, r: &DmRequestDto, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let sentence = asking(r, self.client.user_id());
        div()
            .id("request-bar")
            .role(Role::Group)
            .aria_label(SharedString::from(sentence.clone()))
            .flex_none()
            .mx(Theme::space(4))
            .mb(Theme::space(4))
            .p(Theme::space(3))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(sentence))
                    .child(
                        note("Accept to reply. Nobody is told if you ignore it.", &t)
                            .text_size(px(t.size.small)),
                    ),
            )
            .child(self.answers(r, "request-bar", cx))
    }
}

impl Focusable for RequestsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RequestsPage {
    /// Your call's picture is beside what's under the header from now on, or isn't
    /// (`call_in_view.rs`).
    pub(crate) fn make_room_for_call(&mut self, gives: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.beside_call, gives) != gives {
            redraw_after_this(cx);
        }
    }
}

impl Render for RequestsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.set_scale(window.scale_factor());
        self.friend_menu.settle(window, cx);
        self.keep_rows(window, cx);
        self.hand_keys(window, cx);
        let header = self.render_header(cx);
        let error = self.render_error();
        let body = match &self.reading {
            Some(reading) => self.render_reading(reading, cx),
            None => {
                let drawn = container_query(cx.processor(
                    |this: &mut Self, room: gpui::Size<Pixels>, window, cx| {
                        let fit = Fit::of(room.width);
                        let tabs = (this.is_tab()).then(|| this.render_tabs(fit, window, cx));
                        let page = div().size_full().flex().flex_col().children(tabs);
                        page.child(this.render_list(fit, cx)).into_any_element()
                    },
                ));
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(drawn.absolute().inset_0())
                    .into_any_element()
            }
        };
        div()
            .id("requests-page")
            .track_focus(&self.focus)
            .key_context(
                match self.reading {
                    Some(_) => format!("{} {}", keys::KEY_CONTEXT, keys::READING),
                    None => keys::KEY_CONTEXT.to_owned(),
                }
                .as_str(),
            )
            .when(self.reading.is_none(), |d| {
                d.on_action(
                    cx.listener(|this, _: &keys::Next, window, cx| this.step(true, window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &keys::Previous, window, cx| {
                        this.step(false, window, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &keys::Open, window, cx| {
                    this.open_row_with_keys(window, cx)
                }))
            })
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(beside_call(
                self.beside_call,
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(error)
                    .child(body),
            ))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext, VisualTestContext};

    use yapp_protocol::friends::FriendsResponse;

    use super::*;
    use crate::a11y_tree;
    use crate::dm_requests::tests::{person, request};
    use crate::form::testing::{offline_client, offline_client_with, run_jobs_until};

    type Heard = Rc<RefCell<Vec<String>>>;

    struct Opened<'a> {
        view: Entity<RequestsPage>,
        cx: &'a mut VisualTestContext,
        heard: Heard,
        asked: Rc<RefCell<Vec<Confirmation>>>,
        rt: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    /// The page with one request from Mira, as an offline client (no server, so it
    /// has no requests feature: every answer is refused by the client itself).
    fn open(cx: &mut TestAppContext) -> Opened<'_> {
        open_with(cx, offline_client())
    }

    /// [`open`], for an offline client whose cache kept a friend request from Ola (so
    /// friends are offered, from the lists kept).
    fn open_with_friend_request(cx: &mut TestAppContext) -> Opened<'_> {
        let mut kept = crate::friends::tests::lists(&[]);
        kept.incoming
            .push(crate::friends::tests::incoming(&person("Ola")));
        open_with_friends(cx, kept)
    }

    fn open_with_friends(cx: &mut TestAppContext, kept: FriendsResponse) -> Opened<'_> {
        let client = offline_client_with(move |cache| async move {
            cache.store_friends(Some(&kept)).await.expect("kept");
        });
        open_with(cx, client)
    }

    /// You asked @zed, whom you can't see, and Ola, whom you can.
    fn open_with_sent(cx: &mut TestAppContext) -> Opened<'_> {
        use crate::friends::tests::{lists, outgoing};
        let mut kept = lists(&[]);
        kept.outgoing.push(outgoing("zed", None));
        kept.outgoing.push(outgoing("ola", Some(&person("Ola"))));
        open_with_friends(cx, kept)
    }

    #[gpui::test]
    fn the_requests_you_sent_are_last_and_can_be_cancelled(cx: &mut TestAppContext) {
        let mut o = open_with_sent(cx);
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(list_labels(&tree), ["Message requests · 1", "Sent · 2"]);
        let rows = tree.with_role("ListItem");
        let rows: Vec<_> = rows.iter().filter_map(|n| n.label.clone()).collect();
        // A stranger shows only as the name typed; someone you can see, by name.
        assert!(rows[1].starts_with("Request to @zed, sent "), "{rows:?}");
        assert!(rows[2].starts_with("Request to Ola, sent "), "{rows:?}");
        tree.labelled("Cancel your request to Ola");
        let id = o.cx.update(|_, cx| o.view.read(cx).sent[0].id);
        click(&mut o, "friend-cancel-0");
        assert_eq!(o.cx.update(|_, cx| o.view.read(cx).cancelling), Some(id));
        settle(&mut o);
        let e = error(&mut o).expect("without the feature, client-core says no");
        assert!(
            e.starts_with("Couldn't cancel your request to @zed: "),
            "{e}"
        );
    }

    #[gpui::test]
    fn after_a_cancel_goes_through_the_page_has_the_keys(cx: &mut TestAppContext) {
        let mut o = open_with_sent(cx);
        let focus = o.cx.update(|_, cx| o.view.read(cx).focus.clone());
        o.cx.update(|window, cx| window.focus(&focus, cx));
        let has_keys = |o: &mut Opened<'_>| {
            let tree = a11y_tree::tree(o.cx);
            Some(&tree.labelled("Cancel your request to @zed").key) == tree.focus.as_ref()
        };
        for _ in 0..20 {
            if has_keys(&mut o) {
                break;
            }
            crate::form::testing::step(o.cx);
        }
        assert!(has_keys(&mut o));
        // Its row and button go with it.
        o.cx.update(|window, cx| {
            o.view.update(cx, |p, cx| {
                p.client.pretend_friends(crate::friends::no_lists());
                p.cancelled("@zed", Ok(()), window, cx)
            })
        });
        o.cx.run_until_parked();
        let page_has_it = o.cx.update(|window, _| focus.is_focused(window));
        assert!(page_has_it, "the page took the keys");
    }

    fn open_with(
        cx: &mut TestAppContext,
        (rt, client, dir): (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir),
    ) -> Opened<'_> {
        cx.update(crate::keys::bind_keys);
        let handle = crate::job::Jobs::on(rt.handle());
        let (mut me, mira) = (person("Me"), person("Mira"));
        me.id = client.user_id();
        let req = request(&me, &[&mira], "are you coming tonight?");
        let (view, cx) = cx.add_window_view(move |_, cx| {
            let mut page = RequestsPage::new(handle, client, Theme::load(false), cx);
            page.requests = vec![req];
            page
        });
        let heard = Heard::default();
        let asked: Rc<RefCell<Vec<Confirmation>>> = Rc::default();
        let (log, questions) = (heard.clone(), asked.clone());
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &RequestsEvent, _| {
                log.borrow_mut().push(match event {
                    RequestsEvent::Accepted(_) => "accepted".to_owned(),
                    RequestsEvent::Confirm(c) => {
                        questions.borrow_mut().push(c.clone());
                        format!("confirm: {}", c.ask.title)
                    }
                    RequestsEvent::Report(subject) => format!("report: {}", subject.title()),
                    RequestsEvent::ChooseWho => "who".to_owned(),
                    RequestsEvent::AddFriend => "add".to_owned(),
                    RequestsEvent::Friends { .. } => "friends".to_owned(),
                    // Said on the page, which each test looks at.
                    RequestsEvent::Failed(_) => return,
                    RequestsEvent::Answered(from, action) => action.spoken(&from.username),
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

    /// Wait for the offline client's answer to reach the page.
    fn settle(o: &mut Opened<'_>) {
        let view = o.view.clone();
        let answered = run_jobs_until(&o.rt, o.cx, |cx| cx.update(|_, cx| !view.read(cx).busy()));
        assert!(answered, "the answer never came back");
    }

    fn error(o: &mut Opened<'_>) -> Option<String> {
        o.cx.update(|_, cx| o.view.read(cx).error.clone())
    }

    #[gpui::test]
    fn each_request_shows_who_what_and_its_answers(cx: &mut TestAppContext) {
        let o = open(cx);
        let tree = a11y_tree::tree(o.cx);
        assert!(
            tree.with_role("List")
                .iter()
                .any(|n| n.label.as_deref() == Some("Message requests"))
        );
        let item = tree
            .with_role("ListItem")
            .into_iter()
            .find(|n| {
                n.label
                    .as_deref()
                    .is_some_and(|l| l.starts_with("Request from Mira: are you coming"))
            })
            .expect("Mira's request");
        assert!(item.accepts("Click"));
        // Each answer names whose request it's for.
        for answer in [
            "Accept the request from Mira",
            "Ignore the request from Mira",
            "Block Mira",
        ] {
            assert_eq!(tree.labelled(answer).role, "Button", "{answer}");
        }
    }

    #[gpui::test]
    fn none_waiting_says_so(cx: &mut TestAppContext) {
        let mut o = open(cx);
        o.cx.update(|_, cx| {
            o.view.update(cx, |p, cx| {
                p.requests.clear();
                p.client.pretend_online();
                cx.notify()
            })
        });
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.labelled("No message requests").role, "Status");
        assert!(tree.with_role("ListItem").is_empty());
        let offered = tree.buttons_in("No message requests");
        assert_eq!(offered, ["Choose who can write to you"]);
        click(&mut o, "requests-who");
        assert_eq!(*o.heard.borrow(), ["who"]);
    }

    #[gpui::test]
    fn without_a_connection_it_doesnt_say_nobody_waits(cx: &mut TestAppContext) {
        let o = open(cx);
        let away = yapp_client_core::ConnectionState::Offline { retry_in_ms: 0 };
        o.view.update(o.cx, |p, cx| {
            p.requests.clear();
            p.client.pretend_connection(away);
            cx.notify();
        });
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("Status", "Not connected"));
        assert!(!tree.has("Status", "No message requests"));
    }

    #[gpui::test]
    fn opening_a_request_shows_it_read_only_with_the_bar(cx: &mut TestAppContext) {
        let mut o = open(cx);
        click(&mut o, "request-0");
        let view = o.view.clone();
        let fetched = run_jobs_until(&o.rt, o.cx, |cx| {
            cx.update(|_, cx| {
                let reading = view.read(cx).reading.as_ref();
                reading.is_some_and(|r| !matches!(r.messages, Remote::Loading))
            })
        });
        assert!(fetched, "the fetch came back");
        let tree = a11y_tree::tree(o.cx);
        let bar = tree.labelled("Mira wants to message you");
        assert_eq!(bar.role, "Group");
        tree.explains(&["Accept to reply. Nobody is told if you ignore it."]);
        assert_eq!(tree.labelled("Mira").role, "Heading");
        tree.labelled("Back to Requests");
        // No composer: nothing here writes.
        assert!(tree.with_role("TextInput").is_empty());
        // Offline, its messages can't be fetched: it says why, with Try again.
        let failed = tree.one("Alert");
        assert!(failed.label.is_some());
        click(&mut o, "requests-back");
        a11y_tree::tree(o.cx).labelled("Message requests");
    }

    #[gpui::test]
    fn accept_asks_the_client_to_accept(cx: &mut TestAppContext) {
        let mut o = open(cx);
        click(&mut o, "request-0");
        click(&mut o, "request-bar-accept");
        settle(&mut o);
        let e = error(&mut o).expect("offline, the client says no");
        assert!(e.starts_with("Couldn't accept it: "), "{e}");
        assert!(o.heard.borrow().is_empty(), "not accepted");
    }

    #[gpui::test]
    fn ignore_asks_the_client_to_ignore(cx: &mut TestAppContext) {
        let mut o = open(cx);
        click(&mut o, "request-list-ignore");
        settle(&mut o);
        let e = error(&mut o).expect("offline, the client says no");
        assert!(e.starts_with("Couldn't ignore it: "), "{e}");
        // The click on the button wasn't also a click on the request.
        assert!(o.cx.update(|_, cx| o.view.read(cx).reading.is_none()));
    }

    #[gpui::test]
    fn block_asks_first_then_blocks_the_one_who_wrote(cx: &mut TestAppContext) {
        let mut o = open(cx);
        click(&mut o, "request-0");
        click(&mut o, "request-bar-block");
        assert_eq!(*o.heard.borrow(), ["confirm: Block Mira?"]);
        assert!(
            o.cx.update(|_, cx| o.view.read(cx).answering.is_none()),
            "nothing sent before yes"
        );
        // Yes: the page blocks Mira (the offline client can't reach the server).
        let yes = o.asked.borrow_mut().pop().expect("the question");
        o.cx.update(|window, cx| (yes.on_yes)(window, cx));
        let blocking =
            o.cx.update(|_, cx| o.view.read(cx).answering.map(|(_, a)| a));
        assert_eq!(blocking, Some(Answer::Block));
        settle(&mut o);
        let e = error(&mut o).expect("offline, blocking fails");
        assert!(e.starts_with("Couldn't block them: "), "{e}");
    }

    fn list_labels(tree: &a11y_tree::A11yTree) -> Vec<String> {
        tree.with_role("List")
            .iter()
            .filter_map(|n| n.label.clone())
            .collect()
    }

    #[gpui::test]
    fn friend_requests_come_first_in_their_own_section(cx: &mut TestAppContext) {
        let o = open_with_friend_request(cx);
        let tree = a11y_tree::tree(o.cx);
        let title = tree.with_role("Heading");
        assert_eq!(title[0].label.as_deref(), Some("Friends"));
        assert_eq!(
            list_labels(&tree),
            ["Friend requests · 1", "Message requests · 1"]
        );
        let ola = tree
            .with_role("ListItem")
            .into_iter()
            .find(|n| {
                n.label
                    .as_deref()
                    .is_some_and(|l| l.starts_with("Ola (@ola) asked to be friends, "))
            })
            .expect("Ola's request");
        assert!(ola.label.is_some());
        // Each answer names the person.
        for button in [
            "Accept Ola's friend request",
            "Decline Ola's friend request",
            "More for Ola's request",
        ] {
            assert_eq!(tree.labelled(button).role, "Button", "{button}");
        }
    }

    #[gpui::test]
    fn without_friends_the_page_is_message_requests_alone(cx: &mut TestAppContext) {
        let o = open(cx);
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.labelled("Message requests").role, "Heading");
        assert_eq!(list_labels(&tree), ["Message requests"]);
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.label.as_deref().is_some_and(|l| l.contains("friend"))),
            "nothing about friends"
        );
    }

    #[gpui::test]
    fn with_nobody_asking_it_says_what_waits_here(cx: &mut TestAppContext) {
        let o = open_with_friend_request(cx);
        o.cx.update(|_, cx| {
            o.view.update(cx, |p, cx| {
                p.requests.clear();
                p.friend_requests.clear();
                p.client.pretend_online();
                cx.notify()
            })
        });
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.labelled("No requests").role, "Status");
    }

    #[gpui::test]
    fn accepting_a_friend_request_asks_client_core_and_offline_says_so(cx: &mut TestAppContext) {
        let mut o = open_with_friend_request(cx);
        click(&mut o, "friend-request-accept-0");
        assert!(matches!(
            o.cx.update(|_, cx| o.view.read(cx).friend_answering),
            Some((_, FriendAnswer::Accept))
        ));
        settle(&mut o);
        assert_eq!(
            error(&mut o).as_deref(),
            Some(format!("Couldn't accept Ola's request: {}", crate::friends::OFFLINE).as_str())
        );
    }

    /// Another request comes in above the one whose Accept has the keys.
    #[gpui::test]
    fn enter_answers_the_friend_you_were_on(cx: &mut TestAppContext) {
        let o = open_with_friend_request(cx);
        let view = o.view.clone();
        let answered: Rc<RefCell<Vec<UserId>>> = Rc::default();
        let log = answered.clone();
        let ola = o.cx.update(|window, cx| {
            cx.observe(&view, move |page, cx| {
                let on_its_way = page.read(cx).friend_answering;
                log.borrow_mut().extend(on_its_way.map(|(user, _)| user));
            })
            .detach();
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            view.read(cx).friend_requests[0].user.id
        });
        // Past Add friend and the tabs.
        for _ in 0..3 {
            crate::form::testing::step(o.cx);
        }
        view.update(o.cx, |p, cx| {
            let per = crate::friends::tests::incoming(&person("Per"));
            p.friend_requests.insert(0, per);
            cx.notify();
        });
        o.cx.run_until_parked();
        o.cx.simulate_keystrokes("enter");
        // It acts as the key comes up.
        let keystroke = gpui::Keystroke::parse("enter").expect("a key");
        o.cx.simulate_event(gpui::KeyUpEvent { keystroke });
        assert_eq!(answered.borrow().first(), Some(&ola));
    }

    #[gpui::test]
    fn declining_a_friend_request_asks_client_core(cx: &mut TestAppContext) {
        let mut o = open_with_friend_request(cx);
        click(&mut o, "friend-request-decline-0");
        settle(&mut o);
        let e = error(&mut o).expect("offline, it can't");
        assert!(e.starts_with("Couldn't decline Ola's request: "), "{e}");
        assert!(o.heard.borrow().is_empty(), "nothing asked first");
    }

    #[gpui::test]
    fn block_from_a_friend_request_s_menu_asks_first(cx: &mut TestAppContext) {
        let mut o = open_with_friend_request(cx);
        click(&mut o, "friend-request-more-0");
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.one("Menu").label.as_deref(), Some("Ola"));
        // This offline client's server takes no reports: Block alone.
        let items: Vec<_> = tree
            .with_role("MenuItem")
            .iter()
            .filter_map(|n| n.label.clone())
            .collect();
        assert_eq!(items, ["Block"]);
        o.cx.simulate_keystrokes("down enter");
        assert_eq!(*o.heard.borrow(), ["confirm: Block Ola?"]);
        // The question gives the keys back to the page once it's answered.
        let view = o.view.clone();
        assert!(
            o.cx.update(|window, cx| view.read(cx).focus.contains_focused(window, cx)),
            "the page has the keys as it asks"
        );
        assert!(
            !o.cx.update(|_, cx| o.view.read(cx).busy()),
            "nothing sent before yes"
        );
        let yes = o.asked.borrow_mut().pop().expect("the question");
        o.cx.update(|window, cx| (yes.on_yes)(window, cx));
        assert!(matches!(
            o.cx.update(|_, cx| o.view.read(cx).friend_answering),
            Some((_, FriendAnswer::Block))
        ));
        settle(&mut o);
        let e = error(&mut o).expect("offline, blocking fails");
        assert!(e.starts_with("Couldn't block Ola: "), "{e}");
    }

    #[gpui::test]
    fn report_on_a_friend_request_opens_the_report_sheet_for_it(cx: &mut TestAppContext) {
        let o = open_with_friend_request(cx);
        let ola =
            o.cx.update(|_, cx| o.view.read(cx).friend_requests[0].user.clone());
        o.cx.update(|window, cx| {
            o.view.update(cx, |p, cx| {
                p.friend_menu.open_at(
                    ola.clone(),
                    gpui::point(gpui::px(10.0), gpui::px(10.0)),
                    window,
                    cx,
                );
                p.friend_more_chose(
                    crate::ui::menu::MenuEvent::Chose(
                        super::super::friend_rows::FriendMore::Report,
                    ),
                    window,
                    cx,
                );
            })
        });
        assert_eq!(*o.heard.borrow(), ["report: Report Ola's friend request"]);
    }

    #[gpui::test]
    fn a_block_confirmed_while_another_answer_is_on_its_way_says_so(cx: &mut TestAppContext) {
        let mut o = open_with_friend_request(cx);
        click(&mut o, "friend-request-more-0");
        o.cx.simulate_keystrokes("down enter");
        let yes = o.asked.borrow_mut().pop().expect("the question");
        // Meanwhile, Accept: then yes to the block.
        click(&mut o, "friend-request-accept-0");
        o.cx.update(|window, cx| (yes.on_yes)(window, cx));
        assert!(
            matches!(
                o.cx.update(|_, cx| o.view.read(cx).friend_answering),
                Some((_, FriendAnswer::Accept))
            ),
            "the accept goes on"
        );
        assert_eq!(
            error(&mut o).as_deref(),
            Some("Couldn't block Ola: another answer is still on its way. Try again in a moment.")
        );
    }

    #[gpui::test]
    fn an_answer_that_went_through_reads_the_lists_again_and_keeps_the_keys_here(
        cx: &mut TestAppContext,
    ) {
        let o = open_with_friend_request(cx);
        let view = o.view.clone();
        let ola =
            o.cx.update(|_, cx| view.read(cx).friend_requests[0].user.clone());
        o.cx.update(|window, cx| {
            view.update(cx, |p, cx| {
                window.focus(&p.focus, cx);
                p.friend_answering = Some((ola.id, FriendAnswer::Accept));
                // The server's new list is heard first, without it: its buttons stay.
                p.client.pretend_friends(crate::friends::tests::lists(&[]));
                p.refresh(cx);
                assert_eq!(p.friend_requests.len(), 1);
                // As the server's yes would come back.
                p.friend_answered(&ola, FriendAnswer::Accept, Ok(()), window, cx);
            })
        });
        o.cx.run_until_parked();
        let (answering, error, focused) = o.cx.update(|window, cx| {
            let p = view.read(cx);
            (
                p.friend_answering,
                p.error.clone(),
                p.focus.contains_focused(window, cx),
            )
        });
        assert_eq!(answering, None);
        assert_eq!(error, None);
        assert!(focused, "the page keeps the keys");
        // For you may list it still.
        assert_eq!(*o.heard.borrow(), ["Accept ola's friend request"]);
        assert!(!o.cx.update(|_, cx| view.read(cx).busy()));
    }

    #[gpui::test]
    fn tab_walks_each_friend_request_s_answers_then_the_messages(cx: &mut TestAppContext) {
        let o = open_with_friend_request(cx);
        let focus = o.cx.update(|_, cx| o.view.read(cx).focus.clone());
        o.cx.update(|window, cx| window.focus(&focus, cx));
        let mut seen = Vec::new();
        for _ in 0..6 {
            crate::form::testing::step(o.cx);
            let tree = a11y_tree::tree(o.cx);
            seen.push(
                tree.nodes
                    .iter()
                    .find(|n| Some(&n.key) == tree.focus.as_ref())
                    .and_then(|n| n.label.clone()),
            );
        }
        let seen: Vec<_> = seen.iter().map(|l| l.as_deref()).collect();
        assert_eq!(
            seen,
            [
                Some("Add friend"),
                Some("Friends"),
                Some("Accept Ola's friend request"),
                Some("Decline Ola's friend request"),
                Some("More for Ola's request"),
                // Then on to the message requests below.
                Some("Request from Mira: are you coming tonight?, just now"),
            ]
        );
    }
}
