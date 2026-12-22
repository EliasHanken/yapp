//! ⌘K / Ctrl+K search overlay: channels by name, people and actions (`palette`), and
//! messages. Cached messages match at once as you type; once you pause, the server's
//! search (every channel you can read) replaces them while online.

use std::ops::Range;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledText, Subscription, Task,
    Window, actions, div, prelude::FluentBuilder, px,
};
use std::time::Duration;

use yapp_client_core::{ClientHandle, ConnectionState, ParsedQuery, SearchScope};
use yapp_domain::{ChannelId, MessageId, Seq, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;

use crate::avatar::{self, ProfileImages};
use crate::icons::{Icon, icon};
use crate::palette::{self, Command, Here};
use crate::ui::avatar::{self as ui_avatar, AvatarSize};
use crate::ui::row::Row;
use crate::ui::section_label::section_label;
use crate::ui::shortcut;

use crate::errors;

use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;

actions!(yapp_search, [SelectNext, SelectPrev]);

const MAX_CHANNELS: usize = 8;
const MAX_MESSAGES: usize = 20;
/// Message search needs this many characters (the trigram index cannot match fewer).
pub const MIN_QUERY_CHARS: usize = 3;

/// A channel or direct-message conversation that search can jump to.
#[derive(Clone)]
pub struct ChannelEntry {
    pub id: ChannelId,
    /// As shown and matched: `# general`, or a conversation's people.
    pub label: String,
    /// Where it lives: the workspace's name, or "Direct message".
    pub context: String,
    /// A channel or a conversation, which decides its group and what's drawn beside it.
    pub kind: EntryKind,
}

/// What a [`ChannelEntry`] is.
#[derive(Clone)]
pub enum EntryKind {
    /// A workspace's channel, drawn with its sidebar icon.
    Channel(Icon),
    /// A direct conversation with these people (not you).
    Conversation(Vec<UserDto>),
}

impl ChannelEntry {
    /// The icon beside it: its own for a channel, people for a group conversation.
    pub(crate) fn icon(&self) -> Icon {
        match &self.kind {
            EntryKind::Channel(icon) => *icon,
            EntryKind::Conversation(_) => Icon::Members,
        }
    }

    /// The one other person, if it's a one-to-one conversation.
    fn other_person(&self) -> Option<&UserDto> {
        match &self.kind {
            EntryKind::Conversation(others) => match others.as_slice() {
                [one] => Some(one),
                _ => None,
            },
            EntryKind::Channel(_) => None,
        }
    }
}

/// Where a message hit is: cached here, only on the server (loaded on opening), or a
/// reply only in a thread (opened in its thread).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Local(i64),
    Remote { message: MessageId, seq: Seq },
    InThread { root: MessageId, reply: Reply },
}

/// A reply to show in its thread: by its row here, or by its id once the thread's
/// replies are fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Held(i64),
    Server(MessageId),
}

impl Target {
    /// Where a cached hit opens: in its thread if it's a reply only there.
    pub fn of_cached(hit: &yapp_client_core::cache::SearchHit) -> Target {
        match hit.in_thread {
            Some(root) => Target::InThread {
                root,
                reply: Reply::Held(hit.local_id),
            },
            None => Target::Local(hit.local_id),
        }
    }

    /// Where a message from the server opens (a search hit, a saved or pinned one): in
    /// the channel at its seq, or in its thread if it's a reply only there; `None` if
    /// it's neither.
    pub fn of_server(m: &yapp_protocol::http::MessageDto) -> Option<Target> {
        match (m.seq, m.thread_root) {
            (Some(seq), _) => Some(Target::Remote { message: m.id, seq }),
            (None, Some(root)) => Some(Target::InThread {
                root,
                reply: Reply::Server(m.id),
            }),
            (None, None) => None,
        }
    }

    /// Whether it opens in a thread, as its row says ("in a thread").
    pub fn in_thread(self) -> bool {
        matches!(self, Target::InThread { .. })
    }
}

#[derive(Clone)]
enum Hit {
    Channel(ChannelEntry),
    Command(Command),
    Person(UserDto),
    Message {
        channel: ChannelEntry,
        target: Target,
        text: String,
        highlight: Option<Range<usize>>,
    },
}

/// The groups results are listed in, each under its header, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    People,
    Channels,
    Messages,
    Actions,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::People => "People",
            Group::Channels => "Channels",
            Group::Messages => "Messages",
            Group::Actions => "Actions",
        }
    }
}

impl Hit {
    fn group(&self) -> Group {
        match self {
            Hit::Person(_) => Group::People,
            Hit::Channel(c) => match c.kind {
                EntryKind::Conversation(_) => Group::People,
                EntryKind::Channel(_) => Group::Channels,
            },
            Hit::Message { .. } => Group::Messages,
            Hit::Command(_) => Group::Actions,
        }
    }

    /// The person whose picture goes beside it, if it's about one person.
    fn person(&self) -> Option<&UserDto> {
        match self {
            Hit::Person(p) => Some(p),
            Hit::Channel(c) | Hit::Message { channel: c, .. } => c.other_person(),
            Hit::Command(_) => None,
        }
    }
}

/// Put `hits` in their groups' order, keeping the order within each group, and drop a
/// person whose one-to-one conversation is listed too: both open the same place.
fn arrange(hits: &mut Vec<Hit>) {
    let talking_to: Vec<UserId> = hits
        .iter()
        .filter_map(|h| match h {
            Hit::Channel(c) => c.other_person().map(|p| p.id),
            _ => None,
        })
        .collect();
    hits.retain(|h| !matches!(h, Hit::Person(p) if talking_to.contains(&p.id)));
    // Stable, so each group keeps the order it was found in.
    hits.sort_by_key(Hit::group);
}

/// The group whose header goes above hit `ix`: set when it's the first of its group.
fn header_above(hits: &[Hit], ix: usize) -> Option<Group> {
    let group = hits.get(ix)?.group();
    let previous = ix.checked_sub(1).and_then(|i| hits.get(i)).map(Hit::group);
    (previous != Some(group)).then_some(group)
}

/// What ⌘K asks its owner to do.
pub enum SearchEvent {
    Open {
        channel: ChannelId,
        message: Option<Target>,
    },
    /// Open (or start) the one-to-one conversation with this person.
    OpenPerson(UserId),
    Run(Command),
    Dismiss,
}

/// How long typing must pause before asking the server.
const SERVER_PAUSE: Duration = Duration::from_millis(250);

/// The server's part of the current query.
enum ServerSearch {
    /// Offline, or nothing in the query the server can search for.
    NotAsked,
    Waiting,
    Done,
    Failed(String),
}

pub struct SearchOverlay {
    input: Entity<TextInput>,
    client: ClientHandle,
    rt: tokio::runtime::Handle,
    server: ServerSearch,
    /// Bumped on every change of the query, so a late answer to an old one is dropped.
    generation: u64,
    _server_task: Option<Task<()>>,
    _people_task: Option<Task<()>>,
    /// The pictures of the people listed.
    images: ProfileImages,
    channels: Vec<ChannelEntry>,
    /// The workspace on screen, where an action would make a voice room.
    workspace: Option<WorkspaceId>,
    /// People you could message, once fetched.
    people: Vec<UserDto>,
    hits: Vec<Hit>,
    selected: usize,
    error: Option<String>,
    query_len: usize,
    theme: Theme,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchOverlay {}

impl Focusable for SearchOverlay {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl SearchOverlay {
    pub fn new(
        client: ClientHandle,
        rt: tokio::runtime::Handle,
        channels: Vec<ChannelEntry>,
        workspace: Option<WorkspaceId>,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(
                "Search channels, people, messages and actions",
                crate::shell::input_colors(&theme),
                cx,
            )
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Changed, _, cx| {
                this.update_query(cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Submit, _, cx| {
                this.open(this.selected, cx)
            }),
            cx.subscribe_in(&input, window, |_, _, _: &Cancel, _, cx| {
                cx.emit(SearchEvent::Dismiss)
            }),
        ];
        let mut this = SearchOverlay {
            input,
            client,
            rt,
            server: ServerSearch::NotAsked,
            generation: 0,
            _server_task: None,
            _people_task: None,
            images: ProfileImages::default(),
            channels,
            workspace,
            people: Vec::new(),
            hits: Vec::new(),
            selected: 0,
            error: None,
            query_len: 0,
            theme,
            _subs: subs,
        };
        this.update_query(cx);
        this.load_people(cx);
        this
    }

    /// Fetch who you could message; matches join the list when they arrive.
    fn load_people(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.people().await });
        self._people_task = Some(cx.spawn(async move |this, cx| {
            let people = job.await;
            let _ = this.update(cx, |this, cx| match people {
                Ok(Ok(people)) => {
                    this.people = people;
                    this.update_query(cx);
                }
                Ok(Err(e)) => log::warn!("loading people for search: {e}"),
                Err(e) => log::warn!("loading people for search: {e}"),
            });
        }));
    }

    fn update_query(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().trim().to_string();
        self.query_len = query.chars().count();
        let needle = query.to_lowercase();
        let mut hits: Vec<Hit> = self
            .channels
            .iter()
            .filter(|c| c.label.to_lowercase().contains(&needle))
            .take(MAX_CHANNELS)
            .cloned()
            .map(Hit::Channel)
            .collect();
        let me = self.client.user_id();
        // Asked each time: you may join or leave voice while the palette is open.
        let here = Here {
            in_voice: self.client.my_voice_channel().is_some(),
            rooms: self
                .workspace
                .is_some_and(|ws| self.client.may_start_rooms(ws)),
        };
        hits.extend(
            palette::commands(&query, here)
                .into_iter()
                .map(Hit::Command),
        );
        hits.extend(
            palette::people(&query, &self.people, me)
                .into_iter()
                .cloned()
                .map(Hit::Person),
        );
        self.error = None;
        if self.query_len >= MIN_QUERY_CHARS {
            match self.client.search(&query, MAX_MESSAGES) {
                Ok(found) => hits.extend(found.into_iter().filter_map(|h| {
                    let channel = self.channel(h.channel_id)?;
                    let (text, highlight) = parse_snippet(&h.snippet);
                    Some(Hit::Message {
                        channel,
                        target: Target::of_cached(&h),
                        text,
                        highlight,
                    })
                })),
                Err(e) => self.error = Some(format!("Search failed: {e}")),
            }
        }
        arrange(&mut hits);
        self.hits = hits;
        self.selected = 0;
        self.ask_server(query, cx);
        cx.notify();
    }

    fn channel(&self, id: ChannelId) -> Option<ChannelEntry> {
        self.channels.iter().find(|c| c.id == id).cloned()
    }

    /// After a pause in typing, search the server and put its message hits in place of
    /// the cached ones (it sees every channel you can read, the cache only some).
    fn ask_server(&mut self, query: String, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        // The server needs words; `from:` and `in:` only narrow them.
        let words = ParsedQuery::parse(&query).text;
        let searchable = words
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|w| w.chars().count() >= 2);
        if !searchable || self.client.connection() != ConnectionState::Online {
            self.server = ServerSearch::NotAsked;
            self._server_task = None;
            return;
        }
        self.server = ServerSearch::Waiting;
        let (client, rt) = (self.client.clone(), self.rt.clone());
        self._server_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SERVER_PAUSE).await;
            let q = query.clone();
            let job = rt.spawn(async move {
                client
                    .search_messages(&q, SearchScope::default(), None)
                    .await
            });
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(page)) => {
                        this.server = ServerSearch::Done;
                        let found: Vec<Hit> = page
                            .messages
                            .into_iter()
                            .filter_map(|m| {
                                let channel = this.channel(m.channel_id)?;
                                // A reply only in a thread opens there (ADR-0015).
                                let target = Target::of_server(&m)?;
                                // As it shows: no markup, a code block's fences gone.
                                let shown = yapp_client_core::format::rendered(&m.body).text;
                                let (text, highlight) = excerpt(&shown, &words);
                                Some(Hit::Message {
                                    channel,
                                    target,
                                    text,
                                    highlight,
                                })
                            })
                            .collect();
                        take_server_messages(&mut this.hits, &mut this.selected, found);
                    }
                    Ok(Err(e)) => {
                        this.server = ServerSearch::Failed(errors::user_message(&e, "the server"))
                    }
                    Err(e) => this.server = ServerSearch::Failed(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(ix) else { return };
        cx.emit(match hit {
            Hit::Channel(c) => SearchEvent::Open {
                channel: c.id,
                message: None,
            },
            Hit::Command(command) => SearchEvent::Run(*command),
            Hit::Person(person) => SearchEvent::OpenPerson(person.id),
            Hit::Message {
                channel, target, ..
            } => SearchEvent::Open {
                channel: channel.id,
                message: Some(*target),
            },
        });
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        if !self.hits.is_empty() {
            self.selected = (self.selected + 1) % self.hits.len();
            cx.notify();
        }
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        if !self.hits.is_empty() {
            self.selected = (self.selected + self.hits.len() - 1) % self.hits.len();
            cx.notify();
        }
    }
}

impl SearchOverlay {
    /// Start fetching the pictures of the people listed, so their rows can show them.
    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .hits
            .iter()
            .filter_map(|h| h.person()?.avatar)
            .collect();
        for id in ids {
            self.images
                .picture(id, AvatarSize::Row.px(), &self.client, &self.rt, cx, |s| {
                    &mut s.images
                });
        }
    }

    /// What goes at the start of a hit's row: a person's picture with their status, or
    /// the icon of the channel or action.
    fn lead(&self, hit: &Hit, ring: Hsla) -> AnyElement {
        let size = AvatarSize::Row;
        if let Some(person) = hit.person() {
            let picture = person
                .avatar
                .and_then(|id| self.images.ready_picture(id, size.px()));
            let picture = avatar::avatar(person, picture, size.px());
            let shown = self.client.status_of(person.id);
            return ui_avatar::with_status(picture, size, shown, ring, &self.theme);
        }
        let shown = match hit {
            Hit::Command(command) => command.icon(),
            Hit::Channel(ch) | Hit::Message { channel: ch, .. } => ch.icon(),
            Hit::Person(_) => Icon::Profile,
        };
        icon(shown, size.px(), self.theme.colors.muted)
            .flex_none()
            .into_any_element()
    }

    /// Hit `ix`'s row: its picture or icon, its name, and where it is or the keys that
    /// run it; a message also shows its text, the match lit.
    fn hit_row(&self, ix: usize, hit: &Hit) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let selected = ix == self.selected;
        let lead = self.lead(hit, if selected { c.selected } else { c.panel });
        let (title, end): (SharedString, Option<String>) = match hit {
            Hit::Channel(ch) => match &ch.kind {
                EntryKind::Channel(_) => (ch.label.clone().into(), Some(ch.context.clone())),
                EntryKind::Conversation(_) => (
                    ch.label.clone().into(),
                    ch.other_person().map(|p| format!("@{}", p.username)),
                ),
            },
            Hit::Person(p) => (
                p.display_name.clone().into(),
                Some(format!("@{}", p.username)),
            ),
            Hit::Command(command) => (command.label().into(), command.keys().map(shortcut::label)),
            Hit::Message {
                channel, target, ..
            } => (
                channel.label.clone().into(),
                target.in_thread().then(|| "in a thread".to_owned()),
            ),
        };
        let aria: SharedString = match &end {
            Some(end) => format!("{title}, {end}").into(),
            None => title.clone(),
        };
        let Hit::Message {
            text, highlight, ..
        } = hit
        else {
            let mut row = Row::new(("search-hit", ix), title)
                .lead(lead)
                .selected(selected);
            if let Some(end) = end {
                row = row.end(
                    div()
                        .flex_none()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(end),
                );
            }
            // The query field keeps the focus; ↑ and ↓ move the choice, not Tab.
            return row.build(&t).tab_stop(false).aria_label(aria);
        };
        let snippet =
            StyledText::new(text.replace('\n', " ")).with_highlights(highlight.clone().map(|r| {
                (
                    r,
                    HighlightStyle {
                        color: Some(c.accent_text),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )
            }));
        div()
            .id(("search-hit", ix))
            .aria_label(aria)
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .px(Theme::space(2))
            .py(Theme::space(1))
            .rounded(px(t.radius.sm))
            .when(selected, |d| d.bg(c.selected))
            .hover(|s| s.bg(c.hover))
            .cursor_pointer()
            .child(div().flex_none().pt(px(2.0)).child(lead))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(t.size.small))
                    .child(
                        div()
                            .flex()
                            .gap(Theme::space(2))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .children(end.map(|end| div().text_color(c.muted).child(end))),
                    )
                    .child(
                        div()
                            .text_color(c.muted)
                            .overflow_hidden()
                            .max_h(px(t.size.small * 2.9))
                            .child(snippet),
                    ),
            )
    }
}

/// Put the server's message hits in place of the cached ones, keeping every other hit,
/// and the selection unless it was on a message.
fn take_server_messages(hits: &mut Vec<Hit>, selected: &mut usize, found: Vec<Hit>) {
    let is_message = |h: &Hit| matches!(h, Hit::Message { .. });
    // Where the chosen hit is once the messages are out, if it isn't one.
    let chosen = match hits.get(*selected) {
        Some(h) if !is_message(h) => {
            Some(hits[..*selected].iter().filter(|h| !is_message(h)).count())
        }
        _ => None,
    };
    hits.retain(|h| !is_message(h));
    let at = hits
        .iter()
        .position(|h| h.group() > Group::Messages)
        .unwrap_or(hits.len());
    let found_len = found.len();
    hits.splice(at..at, found);
    *selected = match chosen {
        Some(ix) if ix >= at => ix + found_len,
        Some(ix) => ix,
        None => 0,
    };
}

/// Split an FTS snippet (match wrapped in `[` `]`) into display text and the highlighted
/// byte range. Only the first marked range is highlighted.
pub fn parse_snippet(snippet: &str) -> (String, Option<Range<usize>>) {
    if let Some(open) = snippet.find('[')
        && let Some(close_rel) = snippet[open + 1..].find(']')
    {
        let close = open + 1 + close_rel;
        let mut text = String::with_capacity(snippet.len());
        text.push_str(&snippet[..open]);
        text.push_str(&snippet[open + 1..close]);
        text.push_str(&snippet[close + 1..]);
        return (text, Some(open..close - 1));
    }
    (snippet.to_string(), None)
}

impl Render for SearchOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let hint = match (&self.server, self.hits.is_empty()) {
            (ServerSearch::Failed(e), _) => Some(format!("Server search failed: {e}")),
            (_, false) => None,
            (_, true) if self.error.is_some() => self.error.clone(),
            (ServerSearch::Waiting, true) => Some("Searching…".into()),
            (ServerSearch::Done, true) => Some("No matches".into()),
            (ServerSearch::NotAsked, true) if self.query_len < MIN_QUERY_CHARS => Some(format!(
                "Type at least {MIN_QUERY_CHARS} characters to search messages"
            )),
            (ServerSearch::NotAsked, true) => Some("No matches in cached messages".into()),
        };
        self.images.set_scale(window.scale_factor());
        self.fetch_pictures(cx);
        let mut rows: Vec<AnyElement> = Vec::with_capacity(self.hits.len());
        for (i, hit) in self.hits.iter().enumerate() {
            if let Some(group) = header_above(&self.hits, i) {
                rows.push(
                    section_label(group.title(), &t)
                        .px(Theme::space(2))
                        .pt(Theme::space(if i == 0 { 1 } else { 3 }))
                        .pb(Theme::space(1))
                        .into_any_element(),
                );
            }
            let row = self
                .hit_row(i, hit)
                .role(Role::ListItem)
                .on_click(cx.listener(move |this, _, _, cx| this.open(i, cx)));
            rows.push(row.into_any_element());
        }
        div()
            .id("search")
            .key_context("Search")
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .role(Role::Dialog)
            .aria_label("Search")
            .w(px(560.0))
            .max_h(px(480.0))
            .flex()
            .flex_col()
            .bg(c.panel)
            .border_1()
            .border_color(c.line)
            .rounded(px(t.radius.md))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .px(Theme::space(4))
                    .py(Theme::space(3))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(t.size.body))
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .id("search-results")
                    .role(Role::List)
                    .aria_label("Results")
                    .flex()
                    .flex_col()
                    .p(Theme::space(2))
                    .overflow_y_scroll()
                    .children(rows)
                    .when_some(hint, |d, h| {
                        d.child(
                            div()
                                .px(Theme::space(3))
                                .py(Theme::space(2))
                                .text_size(px(t.size.small))
                                .text_color(c.muted)
                                .child(h),
                        )
                    }),
            )
    }
}

/// The part of `body` to show for a server hit, and where in it the first word of
/// `query` matches (as a word or the start of one, any case), for highlighting.
pub fn excerpt(body: &str, query: &str) -> (String, Option<Range<usize>>) {
    const CONTEXT_BEFORE: usize = 40;
    const WIDTH: usize = 100;
    let terms: Vec<Vec<char>> = query
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| w.chars().flat_map(char::to_lowercase).collect())
        .collect();
    let found = word_starts(body).find_map(|start| {
        terms
            .iter()
            .find_map(|t| prefix_len(&body[start..], t).map(|len| start..start + len))
    });
    let chars = body.chars().count();
    if chars <= WIDTH {
        return (body.to_owned(), found);
    }
    let match_char = found
        .as_ref()
        .map_or(0, |r| body[..r.start].chars().count());
    let first = match_char.saturating_sub(CONTEXT_BEFORE).min(chars - WIDTH);
    let byte_at = |c: usize| body.char_indices().nth(c).map_or(body.len(), |(i, _)| i);
    let (from, to) = (byte_at(first), byte_at(first + WIDTH));
    let lead = if from > 0 { "…" } else { "" };
    let tail = if to < body.len() { "…" } else { "" };
    let text = format!("{lead}{}{tail}", &body[from..to]);
    let shift = |i: usize| i - from + lead.len();
    let range = found
        .filter(|r| r.start >= from && r.end <= to)
        .map(|r| shift(r.start)..shift(r.end));
    (text, range)
}

/// Byte offsets where words start in `text`.
fn word_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    let mut prev_alnum = false;
    text.char_indices().filter_map(move |(i, ch)| {
        let starts = ch.is_alphanumeric() && !prev_alnum;
        prev_alnum = ch.is_alphanumeric();
        starts.then_some(i)
    })
}

/// If `text` starts with `term` (already lowercase), ignoring case: the bytes it covers.
fn prefix_len(text: &str, term: &[char]) -> Option<usize> {
    let mut want = term.iter();
    let mut next = want.next();
    for (i, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            match next {
                Some(w) if *w == lower => next = want.next(),
                Some(_) => return None,
                None => return Some(i),
            }
        }
        if next.is_none() {
            return Some(i + ch.len_utf8());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn general() -> ChannelEntry {
        ChannelEntry {
            id: ChannelId::new(),
            label: "# general".into(),
            context: "Acme".into(),
            kind: EntryKind::Channel(Icon::Channel),
        }
    }

    /// Slice 7: a reply only in a thread, found here or on the server, opens in its
    /// thread and says so; one also sent to the channel opens in the channel.
    #[test]
    fn a_search_hit_in_a_thread_opens_it_there() {
        let root = MessageId::new();
        let cached = yapp_client_core::cache::SearchHit {
            channel_id: ChannelId::new(),
            local_id: 7,
            snippet: "zebra".into(),
            in_thread: Some(root),
        };
        // By its row here: one not sent yet has no id (#237 review).
        let target = Target::of_cached(&cached);
        assert_eq!(
            target,
            Target::InThread {
                root,
                reply: Reply::Held(7)
            }
        );
        assert!(target.in_thread(), "marked \"in a thread\"");
        let in_channel = yapp_client_core::cache::SearchHit {
            in_thread: None,
            ..cached
        };
        assert_eq!(Target::of_cached(&in_channel), Target::Local(7));
        assert!(!Target::Local(7).in_thread());
    }

    fn message(text: &str) -> Hit {
        Hit::Message {
            channel: general(),
            target: Target::Local(1),
            text: text.into(),
            highlight: None,
        }
    }

    fn person(username: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: username.into(),
            avatar: None,
            bot: false,
        }
    }

    fn conversation_with(people: &[UserDto]) -> Hit {
        Hit::Channel(ChannelEntry {
            id: ChannelId::new(),
            label: people.iter().map(|p| p.username.clone()).collect(),
            context: "Direct message".into(),
            kind: EntryKind::Conversation(people.to_vec()),
        })
    }

    #[test]
    fn results_are_grouped_as_people_channels_messages_then_actions() {
        let (alice, bob) = (person("alice"), person("bob"));
        let mut hits = vec![
            Hit::Channel(general()),
            conversation_with(std::slice::from_ref(&alice)),
            Hit::Command(Command::Settings),
            Hit::Person(bob),
            message("hello"),
            Hit::Command(Command::NewChannel),
        ];
        arrange(&mut hits);
        assert_eq!(
            kinds(&hits),
            [
                "alice",
                "bob",
                "# general",
                "hello",
                "Open settings",
                "New channel"
            ]
        );
    }

    #[test]
    fn a_friend_you_already_talk_to_is_listed_once() {
        let (alice, bob) = (person("alice"), person("bob"));
        let mut hits = vec![
            conversation_with(std::slice::from_ref(&alice)),
            conversation_with(&[bob.clone(), person("carol")]),
            Hit::Person(alice),
            Hit::Person(bob),
        ];
        arrange(&mut hits);
        assert_eq!(
            kinds(&hits),
            ["alice", "bobcarol", "bob"],
            "the conversation stands for alice; a group doesn't stand for bob"
        );
    }

    #[test]
    fn each_group_has_one_header_over_its_first_result() {
        let hits = vec![
            Hit::Person(person("alice")),
            Hit::Person(person("bob")),
            Hit::Channel(general()),
            Hit::Command(Command::Settings),
            Hit::Command(Command::NewChannel),
        ];
        let headers: Vec<_> = (0..hits.len()).map(|i| header_above(&hits, i)).collect();
        assert_eq!(
            headers,
            [
                Some(Group::People),
                None,
                Some(Group::Channels),
                Some(Group::Actions),
                None
            ]
        );
        assert_eq!(header_above(&hits, 9), None, "past the end");
    }

    fn kinds(hits: &[Hit]) -> Vec<String> {
        hits.iter()
            .map(|h| match h {
                Hit::Channel(c) => c.label.clone(),
                Hit::Command(c) => c.label().to_owned(),
                Hit::Person(p) => p.username.clone(),
                Hit::Message { text, .. } => text.clone(),
            })
            .collect()
    }

    #[test]
    fn the_servers_messages_replace_only_messages() {
        let mut hits = vec![
            Hit::Channel(general()),
            message("cached"),
            Hit::Command(Command::Settings),
        ];
        let mut selected = 2;
        take_server_messages(
            &mut hits,
            &mut selected,
            vec![message("from server"), message("and more")],
        );
        assert_eq!(
            kinds(&hits),
            ["# general", "from server", "and more", "Open settings"],
            "in the messages' place, before the actions"
        );
        assert_eq!(selected, 3, "still on the action");

        let mut selected = 1;
        take_server_messages(&mut hits, &mut selected, vec![]);
        assert_eq!(kinds(&hits), ["# general", "Open settings"]);
        assert_eq!(selected, 0, "the message it was on is gone");
    }

    #[test]
    fn an_excerpt_highlights_where_a_word_starts_matching() {
        assert_eq!(
            excerpt("Who brings the Boardgames?", "board"),
            ("Who brings the Boardgames?".to_owned(), Some(15..20))
        );
        assert_eq!(
            excerpt("aboard the boat", "boa"),
            ("aboard the boat".to_owned(), Some(11..14)),
            "only at the start of a word"
        );
        assert_eq!(excerpt("nothing here", "zebra").1, None);
        let long = format!("{} needle {}", "hay ".repeat(40), "stack ".repeat(40));
        let (text, range) = excerpt(&long, "needle");
        let range = range.unwrap();
        assert_eq!(&text[range.clone()], "needle");
        assert!(text.starts_with('…') && text.ends_with('…'), "{text}");
        assert!(text.chars().count() < 120, "trimmed around the match");
        let (text, range) = excerpt("Ärger über Öl", "öl");
        assert_eq!(&text[range.unwrap()], "Öl", "non-ASCII case");
    }

    #[test]
    fn snippet_markers_become_a_highlight_range() {
        assert_eq!(
            parse_snippet("ab [cd] ef"),
            ("ab cd ef".to_string(), Some(3..5))
        );
        assert_eq!(
            parse_snippet("…今日は[良い天]気"),
            ("…今日は良い天気".to_string(), Some(12..21))
        );
        assert_eq!(
            parse_snippet("no markers"),
            ("no markers".to_string(), None)
        );
        assert_eq!(
            parse_snippet("open [only"),
            ("open [only".to_string(), None)
        );
    }
}
