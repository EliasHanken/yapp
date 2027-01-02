//! ⌘K / Ctrl+K: channels by name, people, every action (`palette`), the settings, and
//! messages, which come last so the rest stays put as they arrive. Cached messages match
//! at once as you type; once you pause, the server's search (every channel you can read)
//! replaces them while online. They're listed channel by channel (`by_channel`). Before you
//! type it shows where you were last, so ⌘K Enter goes back there, and what fits right now.

mod by_channel;
mod filters;
#[cfg(test)]
mod shell_tests;

use std::ops::Range;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement, ParentElement, Render, Role,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledText,
    Subscription, Task, Window, actions, div, prelude::FluentBuilder, px,
};
use std::time::Duration;

use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, ParsedQuery, SearchScope};
use yapp_domain::{ChannelId, MessageId, Seq, Standing, UserId};
use yapp_protocol::http::{MessageDto, SearchResponse, UserDto};

use crate::avatar::{self, ProfileImages};
use crate::form;
use crate::icons::{Icon, icon};
use crate::message_list::{now_ms, past_label};
use crate::palette::{self, Command, Here, ToAside};
use crate::ui::avatar::{self as ui_avatar, AvatarSize};
use crate::ui::button::secondary_button;
use crate::ui::empty_state::{empty_state, moves_row};
use crate::ui::focus::reachable;
use crate::ui::note::note;
use crate::ui::problem::not_yet;
use crate::ui::row::Row;
use crate::ui::say::politely;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::ui::shortcut;

use crate::errors;

use crate::paged::Tab as _;
use crate::paged::find::Found as FoundOn;
use crate::running::{RunPage, pages};
use crate::settings::SettingsTab;
use crate::settings::find::{self, Found};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::theme::contrast::over;
use by_channel::{Arrivals, Which};
use filters::{Choice, Filter};

actions!(yapp_search, [SelectNext, SelectPrev]);

pub(crate) const KEY_CONTEXT: &str = "Search";

/// Beside an action that ends something, as that runs.
const ON: &str = "On";

/// How many settings are offered at most.
const MAX_SETTINGS: usize = 5;
const MAX_CHANNELS: usize = 8;
/// How many of the places you were last are shown before you type.
const MAX_BEEN: usize = 5;
/// How many actions are offered at most: what's further down fits badly.
const MAX_ACTIONS: usize = 6;
const MAX_MESSAGES: usize = 20;
/// Message search needs this many characters (the trigram index cannot match fewer).
pub const MIN_QUERY_CHARS: usize = 3;
/// A long name gives way to where and when.
const MAX_AUTHOR_WIDTH: f32 = 200.0;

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

/// A panel of the open channel.
#[derive(Clone)]
pub struct PanelEntry {
    pub key: PanelKey,
    pub title: String,
    /// The channel, as shown: `# games`.
    pub place: String,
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

    /// A channel's name as `in:` takes it; none for a conversation.
    fn channel_name(&self) -> Option<&str> {
        match self.kind {
            EntryKind::Channel(_) => Some(self.label.trim_start_matches('#').trim()),
            EntryKind::Conversation(_) => None,
        }
    }

    /// Where a message was sent, after its author's name: "in #general".
    fn place(&self) -> String {
        match self.kind {
            EntryKind::Channel(_) => format!("in {}", self.label),
            EntryKind::Conversation(_) => format!("in your messages with {}", self.label),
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
    /// One of the open channel's panels.
    Panel(PanelEntry),
    Command(Command),
    /// Talking aside to someone in your call.
    Aside(ToAside),
    /// A setting, or a page of them.
    Setting(Found),
    /// A page that runs the open workspace, or what's on one.
    Running(FoundOn<RunPage>),
    Person(UserDto),
    /// What the filter being typed can be completed with; listed alone.
    Choice(Choice),
    Message {
        channel: ChannelEntry,
        which: Which,
        target: Target,
        author: UserDto,
        sent_at_ms: i64,
        text: String,
        highlight: Option<Range<usize>>,
    },
}

/// The groups results are listed in, each under its header, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Choices(&'static str),
    /// Before you type: where you were last.
    Been,
    People,
    Channels,
    Panels,
    /// Before you type: what fits right now.
    AtHand,
    Actions,
    Running,
    Settings,
    Messages,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Choices(title) => title,
            Group::Been => "Where you were",
            Group::AtHand => "Right now",
            Group::People => "People",
            Group::Channels => "Channels",
            Group::Panels => "Panels in this channel",
            Group::Messages => "Messages",
            Group::Actions => "Actions",
            Group::Running => "This workspace",
            Group::Settings => "Settings",
        }
    }
}

impl Hit {
    /// The group it's in before you type.
    fn group_at_rest(&self) -> Group {
        match self {
            Hit::Channel(_) => Group::Been,
            Hit::Command(_) | Hit::Aside(_) => Group::AtHand,
            other => other.group(),
        }
    }

    fn group(&self) -> Group {
        match self {
            Hit::Choice(choice) => Group::Choices(choice.filter.title()),
            Hit::Person(_) => Group::People,
            Hit::Channel(c) => match c.kind {
                EntryKind::Conversation(_) => Group::People,
                EntryKind::Channel(_) => Group::Channels,
            },
            Hit::Panel(_) => Group::Panels,
            Hit::Message { .. } => Group::Messages,
            Hit::Command(_) | Hit::Aside(_) => Group::Actions,
            Hit::Setting(_) => Group::Settings,
            Hit::Running(_) => Group::Running,
        }
    }

    /// The person whose picture goes beside it, if it's about one person.
    fn person(&self) -> Option<&UserDto> {
        match self {
            Hit::Person(p) | Hit::Message { author: p, .. } => Some(p),
            Hit::Choice(choice) => choice.person.as_ref(),
            Hit::Channel(c) => c.other_person(),
            Hit::Panel(_) | Hit::Command(_) | Hit::Aside(_) | Hit::Setting(_) | Hit::Running(_) => {
                None
            }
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
    let messages = hits.partition_point(|h| h.group() < Group::Messages);
    by_channel::sort(&mut hits[messages..]);
}

/// The group whose header goes above hit `ix`, each hit being in `group`: set when it's
/// the first of its group.
fn header_above(hits: &[Hit], ix: usize, group: impl Fn(&Hit) -> Group) -> Option<Group> {
    let this = group(hits.get(ix)?);
    let previous = ix.checked_sub(1).and_then(|i| hits.get(i)).map(group);
    (previous != Some(this)).then_some(this)
}

/// What ⌘K asks its owner to do.
#[derive(Clone)]
pub enum SearchEvent {
    Open {
        channel: ChannelId,
        message: Option<Target>,
    },
    /// Open this panel of the open channel.
    OpenPanel(PanelKey),
    /// Open (or start) the one-to-one conversation with this person.
    OpenPerson(UserId),
    Run(Command),
    TalkAside(UserId),
    OpenSetting(Found),
    OpenRunning(FoundOn<RunPage>),
    Dismiss,
}

/// How long typing must pause before asking the server.
const SERVER_PAUSE: Duration = Duration::from_millis(250);

/// Over what search found without a connection.
const ONLY_HERE: &str = "Only what's on this computer";

/// The server's part of the current query.
enum ServerSearch {
    /// Nothing in the query the server can search for.
    NotAsked,
    /// Not connected: only what's on this computer is found.
    OnlyHere,
    Waiting,
    /// Answered; there may be `more` messages than are listed.
    Done {
        more: bool,
    },
    Failed(String),
}

pub struct SearchOverlay {
    input: Entity<TextInput>,
    client: ClientHandle,
    rt: crate::job::Jobs,
    server: ServerSearch,
    /// Bumped on every change of the query, so a late answer to an old one is dropped.
    generation: u64,
    _server_task: Option<Task<()>>,
    _people_task: Option<Task<()>>,
    /// The pictures of the people listed.
    images: ProfileImages,
    channels: Vec<ChannelEntry>,
    panels: Vec<PanelEntry>,
    /// The settings pages you have; what's on them is found too.
    settings_pages: Vec<SettingsTab>,
    /// Where you stand in the open workspace, whose own pages are found too.
    standing: Option<Standing>,
    /// Which actions fit now; the shell keeps it so ([`Self::offer`]).
    here: Here,
    /// Where you were, last first.
    been: Vec<ChannelId>,
    /// Nothing is typed: the list is where you were and what's at hand.
    at_rest: bool,
    /// People you could message, once fetched.
    people: Vec<UserDto>,
    hits: Vec<Hit>,
    /// What the server added to what was found here.
    arrivals: Arrivals,
    /// The one Enter opens. None once the action or message chosen is gone, until you choose
    /// again.
    selected: Option<usize>,
    /// Where the results are scrolled to.
    scroll: ScrollHandle,
    /// The keys moved the choice: it's brought into sight at the next draw, which knows what's
    /// above it.
    brings_choice: bool,
    error: Option<String>,
    query_len: usize,
    /// The filter being typed, while its choices are what's listed.
    choosing: Option<Filter>,
    /// The dialog, which Tab stays in.
    scope: FocusHandle,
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
        rt: crate::job::Jobs,
        channels: Vec<ChannelEntry>,
        here: Here,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(
                "Search channels, people, messages, actions and settings",
                crate::shell::input_colors(&theme),
                cx,
            )
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Changed, _, cx| {
                this.update_query(cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Submit, _, cx| {
                if let Some(chosen) = this.selected {
                    this.open(chosen, cx)
                }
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
            panels: Vec::new(),
            settings_pages: Vec::new(),
            standing: None,
            here,
            been: Vec::new(),
            at_rest: false,
            people: Vec::new(),
            hits: Vec::new(),
            arrivals: Arrivals::default(),
            selected: Some(0),
            scroll: ScrollHandle::new(),
            brings_choice: false,
            error: None,
            query_len: 0,
            choosing: None,
            scope: cx.focus_handle(),
            theme,
            _subs: subs,
        };
        this.update_query(cx);
        this.load_people(cx);
        this
    }

    /// Find these panels by name too.
    pub(crate) fn with_panels(mut self, panels: Vec<PanelEntry>) -> Self {
        self.panels = panels;
        self
    }

    /// Find the settings on these pages too.
    pub(crate) fn with_settings(mut self, pages: Vec<SettingsTab>) -> Self {
        self.settings_pages = pages;
        self
    }

    /// Find what runs the open workspace too, where you stand at `me`.
    pub(crate) fn with_running(mut self, me: Option<Standing>) -> Self {
        self.standing = me;
        self
    }

    /// Offer first the places you've `been`, last first.
    pub(crate) fn with_places(mut self, been: Vec<ChannelId>, cx: &mut Context<Self>) -> Self {
        self.been = been;
        self.update_query(cx);
        self
    }

    /// Before you type: where you were last, else the first places there are, and what
    /// fits right now.
    fn rest(&mut self) {
        let been = self.been.iter().filter_map(|id| self.channel(*id));
        let mut places: Vec<ChannelEntry> = been.take(MAX_BEEN).collect();
        self.at_rest = !places.is_empty();
        if places.is_empty() {
            places = self.channels.iter().take(MAX_CHANNELS).cloned().collect();
        }
        let at_hand = palette::at_hand(&self.here).into_iter().map(Hit::Command);
        self.hits = places
            .into_iter()
            .map(Hit::Channel)
            .chain(at_hand)
            .collect();
        if !self.at_rest {
            arrange(&mut self.hits);
        }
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
        self.at_rest = false;
        self.arrivals = Arrivals::default();
        // What's found now is another list, and the first of it is chosen.
        self.brings_choice = true;
        if self.offer_choices(cx) {
            return;
        }
        let query = self.input.read(cx).text().trim().to_string();
        let since = since(&query);
        self.query_len = query.chars().count();
        if query.is_empty() {
            self.error = None;
            self.rest();
            self.selected = Some(0);
            self.ask_server(query, cx);
            return cx.notify();
        }
        let needle = query.to_lowercase();
        let mut hits: Vec<Hit> = self
            .channels
            .iter()
            .filter(|c| c.label.to_lowercase().contains(&needle))
            .take(MAX_CHANNELS)
            .cloned()
            .map(Hit::Channel)
            .collect();
        let panels = self.panels.iter();
        let panels = panels.filter(|panel| panel.title.to_lowercase().contains(&needle));
        hits.extend(panels.cloned().map(Hit::Panel));
        let me = self.client.user_id();
        hits.extend(self.actions(&query));
        let settings = crate::paged::find::matching(&query, &self.settings_pages, |tab, name| {
            find::offered(&self.client, tab, name, cx)
        });
        hits.extend(settings.into_iter().take(MAX_SETTINGS).map(Hit::Setting));
        if let Some(me) = self.standing {
            let pages = pages::pages_for(me, &self.client);
            let running = crate::paged::find::matching(&query, &pages, |page, name| {
                pages::goes_by_itself(page, name) && page.has(name, me, &self.client)
            });
            hits.extend(running.into_iter().take(MAX_SETTINGS).map(Hit::Running));
        }
        hits.extend(
            palette::people(&query, &self.people, me)
                .into_iter()
                .cloned()
                .map(Hit::Person),
        );
        self.error = None;
        if self.query_len >= MIN_QUERY_CHARS {
            match self.client.search_since(&query, since, MAX_MESSAGES) {
                Ok(found) => hits.extend(found.into_iter().filter_map(|h| {
                    let channel = self.channel(h.channel_id)?;
                    let (text, highlight) = parse_snippet(&h.snippet);
                    Some(Hit::Message {
                        channel,
                        which: h.id.map_or(Which::Waiting(h.local_id), Which::Sent),
                        target: Target::of_cached(&h),
                        author: h.author,
                        sent_at_ms: h.created_at_ms,
                        text,
                        highlight,
                    })
                })),
                Err(e) => self.error = Some(format!("Search failed: {e}")),
            }
        }
        arrange(&mut hits);
        self.hits = hits;
        self.selected = Some(0);
        self.ask_server(query, cx);
        cx.notify();
    }

    /// The actions for `query`.
    fn actions(&self, query: &str) -> Vec<Hit> {
        let commands = palette::best(query, &self.here, MAX_ACTIONS).into_iter();
        let asides = palette::asides(query, &self.here).cloned();
        commands
            .map(Hit::Command)
            .chain(asides.map(Hit::Aside))
            .collect()
    }

    pub(crate) fn here(&self) -> &Here {
        &self.here
    }

    /// Which actions fit is `here` now: list those, in place of the ones that did. The rest
    /// stays, and so does the choice, unless it was an action that's gone: then nothing is
    /// chosen, so that Enter can't run another than the one you were looking at.
    pub(crate) fn offer(&mut self, here: Here, cx: &App) {
        if self.here == here {
            return;
        }
        self.here = here;
        if self.choosing.is_some() {
            return;
        }
        let query = self.input.read(cx).text().trim();
        let fitting = match query.is_empty() {
            true => {
                let at_hand = palette::at_hand(&self.here).into_iter();
                at_hand.map(Hit::Command).collect()
            }
            false => self.actions(query),
        };
        let group = match self.at_rest {
            true => Hit::group_at_rest,
            false => Hit::group,
        };
        take_commands(&mut self.hits, &mut self.selected, fitting, group);
    }

    /// While a filter is being typed, list what it can be completed with instead of
    /// results. Not once it's complete, nor for a name nobody here has.
    fn offer_choices(&mut self, cx: &mut Context<Self>) -> bool {
        self.choosing = None;
        let input = self.input.read(cx).text();
        let Some((filter, typed)) = filters::being_typed(input) else {
            return false;
        };
        let choices = match filter {
            Filter::From => filters::people(typed, &self.everyone()),
            Filter::In => filters::channels(typed, &self.channels),
            Filter::When => filters::times(typed),
        };
        let complete = choices.iter().any(|c| c.value.eq_ignore_ascii_case(typed));
        if complete || (choices.is_empty() && !typed.is_empty()) {
            return false;
        }
        self.choosing = Some(filter);
        self.hits = choices.into_iter().map(Hit::Choice).collect();
        self.selected = Some(0);
        self.error = None;
        // An answer still on its way was to an older query.
        self.generation += 1;
        self.server = ServerSearch::NotAsked;
        self._server_task = None;
        cx.notify();
        true
    }

    /// Everyone whose messages you could look for: who you can message, who you talk
    /// with, and you.
    fn everyone(&self) -> Vec<UserDto> {
        let talked_with = self.channels.iter().flat_map(|c| match &c.kind {
            EntryKind::Conversation(others) => others.as_slice(),
            EntryKind::Channel(_) => &[],
        });
        let me = self.client.user();
        let mut everyone: Vec<UserDto> = Vec::new();
        for person in self.people.iter().chain(talked_with).chain([&me]) {
            if !everyone.iter().any(|p| p.id == person.id) {
                everyone.push(person.clone());
            }
        }
        everyone
    }

    /// A filter's button: write the filter into the field and offer what completes it.
    fn begin_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        let query = filters::begin(self.input.read(cx).text(), filter);
        self.input.update(cx, |input, cx| input.set_text(query, cx));
        window.focus(&self.input.focus_handle(cx), cx);
    }

    fn channel(&self, id: ChannelId) -> Option<ChannelEntry> {
        self.channels.iter().find(|c| c.id == id).cloned()
    }

    /// Where to search the server for `query`. Whoever its `from:` names, by id: this
    /// device may hold nothing of theirs to know the name from.
    fn scope(&self, query: &ParsedQuery) -> SearchScope {
        let from = query.from.as_deref();
        let named = |p: &UserDto| from.is_some_and(|name| p.username.eq_ignore_ascii_case(name));
        SearchScope {
            author: self.everyone().into_iter().find(named).map(|p| p.id),
            ..Default::default()
        }
    }

    /// After a pause in typing, search the server and put its message hits in place of
    /// the cached ones (it sees every channel you can read, the cache only some).
    fn ask_server(&mut self, query: String, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let since = since(&query);
        // The server needs words; the filters only narrow them.
        let parsed = ParsedQuery::parse(&query);
        let scope = self.scope(&parsed);
        let words = parsed.text;
        let searchable = words
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|w| w.chars().count() >= 2);
        let connected = self.client.connection() == ConnectionState::Online;
        if !searchable || !connected {
            self.server = match searchable {
                true => ServerSearch::OnlyHere,
                false => ServerSearch::NotAsked,
            };
            self._server_task = None;
            return;
        }
        self.server = ServerSearch::Waiting;
        let (client, rt) = (self.client.clone(), self.rt.clone());
        self._server_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SERVER_PAUSE).await;
            let q = query.clone();
            let job = rt.spawn(async move { client.search_messages(&q, scope, None).await });
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(page)) => this.answered(page, &words, since),
                    Ok(Err(ClientError::Network(_)))
                        if this.client.connection() != ConnectionState::Online =>
                    {
                        this.server = ServerSearch::OnlyHere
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

    /// The server's answer to a search for `words`: its messages, in place of the cached ones.
    fn answered(&mut self, page: SearchResponse, words: &str, since: Option<i64>) {
        let in_time = |m: &MessageDto| since.is_none_or(|since| unix_ms(m.created_at) >= since);
        // Older ones than these are too old as well, if one of them is.
        let more = page.has_more && page.messages.iter().all(in_time);
        let fitting = page.messages.iter().filter(|m| in_time(m)).count();
        let found = page.messages.into_iter().filter_map(|m| {
            // The server doesn't know `when:`; its hits are the newest, so the recent ones
            // are among them.
            if !in_time(&m) {
                return None;
            }
            let channel = self.channel(m.channel_id)?;
            // A reply only in a thread opens there (ADR-0015).
            let target = Target::of_server(&m)?;
            // As it shows: no markup, a code block's fences gone.
            let shown = yapp_client_core::format::rendered(&m.body).text;
            let (text, highlight) = excerpt(&shown, words);
            Some(Hit::Message {
                channel,
                which: Which::Sent(m.id),
                target,
                sent_at_ms: unix_ms(m.created_at),
                author: m.author,
                text,
                highlight,
            })
        });
        let found: Vec<Hit> = found.collect();
        // One whose channel isn't known here isn't listed.
        let more = more || found.len() < fitting;
        self.server = ServerSearch::Done { more };
        let chosen = self.selected;
        self.arrivals = take_server_messages(&mut self.hits, &mut self.selected, found);
        // It may have gone down, out of sight.
        self.brings_choice |= self.selected != chosen;
    }

    /// There's a connection again: ask for what was only looked for here.
    pub(crate) fn connected(&mut self, cx: &mut Context<Self>) {
        if matches!(self.server, ServerSearch::OnlyHere) {
            let query = self.input.read(cx).text().to_owned();
            self.ask_server(query, cx);
            cx.notify();
        }
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(ix) else { return };
        if let Hit::Choice(choice) = hit {
            let query = filters::complete(self.input.read(cx).text(), choice);
            self.input.update(cx, |input, cx| input.set_text(query, cx));
            return;
        }
        cx.emit(match hit {
            Hit::Channel(c) => SearchEvent::Open {
                channel: c.id,
                message: None,
            },
            Hit::Panel(panel) => SearchEvent::OpenPanel(panel.key.clone()),
            // Completed above.
            Hit::Choice(_) => return,
            Hit::Command(command) => SearchEvent::Run(*command),
            Hit::Aside(one) => SearchEvent::TalkAside(one.user),
            Hit::Setting(found) => SearchEvent::OpenSetting(*found),
            Hit::Running(found) => SearchEvent::OpenRunning(*found),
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
            let next = self.selected.map_or(0, |ix| ix + 1);
            self.selected = Some(next % self.hits.len());
            self.brings_choice = true;
            cx.notify();
        }
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        if !self.hits.is_empty() {
            let from = self.selected.unwrap_or(0);
            self.selected = Some((from + self.hits.len() - 1) % self.hits.len());
            self.brings_choice = true;
            cx.notify();
        }
    }
}

impl SearchOverlay {
    /// "From", "In" and "When" under the field, each naming what it's set to.
    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let query = ParsedQuery::parse(self.input.read(cx).text());
        let everyone = self.everyone();
        let buttons = Filter::ALL.into_iter().enumerate().map(|(i, filter)| {
            let label = filter.button(&query, &everyone);
            let set = filter.is_set(&query);
            div()
                .id(("search-filter", i))
                .role(Role::Button)
                .aria_label(format!("Filter: {label}"))
                .map(reachable)
                .max_w(px(MAX_AUTHOR_WIDTH))
                .truncate()
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(c.line)
                .text_size(px(t.size.small))
                .text_color(if set { c.accent_text } else { c.soft })
                .when(set, |d| d.bg(c.accent_pill))
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |this, _, window, cx| this.begin_filter(filter, window, cx)),
                )
                .child(label)
        });
        div()
            .pt(Theme::space(2))
            .flex()
            .gap(Theme::space(2))
            .children(buttons)
    }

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
            let c = &self.theme.colors;
            let picture = avatar::avatar_of(&self.client, person, picture, size.px(), c);
            let shown = self.client.status_of(person.id);
            return ui_avatar::with_status(picture, size, shown, ring, &self.theme);
        }
        let shown = match hit {
            Hit::Command(command) => command.icon(),
            Hit::Aside(_) => Icon::TalkAside,
            Hit::Setting(found) => found.tab.icon(),
            Hit::Running(found) => found.tab.icon(),
            Hit::Choice(choice) => choice.icon,
            Hit::Channel(ch) => ch.icon(),
            Hit::Panel(_) => Icon::Apps,
            Hit::Person(_) | Hit::Message { .. } => Icon::Profile,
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
        let selected = Some(ix) == self.selected;
        let lead = self.lead(
            hit,
            if selected {
                over(c.selected, c.panel).into()
            } else {
                c.panel
            },
        );
        let (title, end): (SharedString, Option<String>) = match hit {
            Hit::Channel(ch) => match &ch.kind {
                EntryKind::Channel(_) => (ch.label.clone().into(), Some(ch.context.clone())),
                EntryKind::Conversation(_) => (
                    ch.label.clone().into(),
                    ch.other_person().map(|p| format!("@{}", p.username)),
                ),
            },
            Hit::Panel(panel) => (panel.title.clone().into(), Some(panel.place.clone())),
            Hit::Person(p) => (
                p.display_name.clone().into(),
                Some(format!("@{}", p.username)),
            ),
            Hit::Command(command) => (command.label().into(), command.keys().map(shortcut::label)),
            Hit::Aside(one) => (one.label.clone().into(), None),
            Hit::Setting(found) => (found.name.into(), found.page().map(str::to_owned)),
            Hit::Running(found) => (found.name.into(), found.page().map(str::to_owned)),
            Hit::Choice(choice) => (choice.label.clone().into(), choice.detail.clone()),
            Hit::Message {
                author,
                target,
                sent_at_ms,
                ..
            } => (
                shown_name(author).to_owned().into(),
                Some(when_and_where(*sent_at_ms, *target)),
            ),
        };
        // What the action ends runs now.
        let on = matches!(hit, Hit::Command(command) if command.ends_what_runs());
        let said = [Some(title.as_ref()), on.then_some(ON), end.as_deref()];
        let aria = SharedString::from(said.into_iter().flatten().collect::<Vec<_>>().join(", "));
        let Hit::Message {
            channel,
            text,
            highlight,
            ..
        } = hit
        else {
            let mut row = Row::new(("search-hit", ix), title)
                .lead(lead)
                .selected(selected);
            if on || end.is_some() {
                let on = on.then(|| {
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.accent_text)
                        .child(ON)
                });
                row = row.end(
                    div()
                        .flex_none()
                        .flex()
                        .gap(Theme::space(2))
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .children(on)
                        .children(end),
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
        // Its channel's name stands over it.
        let place = channel.place();
        div()
            .id(("search-hit", ix))
            .aria_label(format!("{aria}, {place}: {text}"))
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
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(MAX_AUTHOR_WIDTH))
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(div().flex_1())
                            .children(end.map(|end| {
                                div()
                                    .flex_none()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.muted)
                                    .child(end)
                            })),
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

/// Where a `when:` in `query` starts, in Unix milliseconds.
fn since(query: &str) -> Option<i64> {
    filters::since(ParsedQuery::parse(query).when?, &jiff::Zoned::now())
}

fn unix_ms(at: time::OffsetDateTime) -> i64 {
    i64::try_from(at.unix_timestamp_nanos() / 1_000_000).unwrap_or_default()
}

/// A message row's right end: when it was sent, and that it's in a thread if so.
fn when_and_where(sent_at_ms: i64, target: Target) -> String {
    let when = past_label(sent_at_ms, now_ms(), &jiff::tz::TimeZone::system());
    match target.in_thread() {
        true => format!("{when} · in a thread"),
        false => when,
    }
}

fn shown_name(person: &UserDto) -> &str {
    match person.display_name.is_empty() {
        true => &person.username,
        false => &person.display_name,
    }
}

/// Put the server's message hits in place of the cached ones, and say which of them are new.
/// They're last, so every other hit stays where it was. The choice stays on what it was on, for
/// that's what's lit as Enter is pressed; on a message that's gone, there is none.
fn take_server_messages(
    hits: &mut Vec<Hit>,
    selected: &mut Option<usize>,
    found: Vec<Hit>,
) -> Arrivals {
    let messages = hits.partition_point(|h| h.group() < Group::Messages);
    let cached = hits.split_off(messages);
    hits.extend(found);
    by_channel::sort(&mut hits[messages..]);
    let chosen = selected.and_then(|ix| cached.get(ix.checked_sub(messages)?));
    if let Some(chosen) = chosen.map(Hit::said) {
        *selected = hits.iter().position(|hit| hit.said() == chosen);
    }
    Arrivals::between(&cached, &hits[messages..])
}

/// Put `fitting` in place of the actions in `hits`, which are listed by `group`. The choice
/// stays on what it was on; on an action that's gone, there is none.
fn take_commands(
    hits: &mut Vec<Hit>,
    selected: &mut Option<usize>,
    fitting: Vec<Hit>,
    group: impl Fn(&Hit) -> Group,
) {
    let theirs = group(&Hit::Command(Command::Settings));
    let start = hits.partition_point(|h| group(h) < theirs);
    let end = hits.partition_point(|h| group(h) <= theirs);
    *selected = match selected.filter(|ix| *ix < hits.len()) {
        // Nothing was listed, or nothing chosen.
        None => *selected,
        Some(ix) if ix < start => Some(ix),
        Some(ix) if ix >= end => Some(ix - end + start + fitting.len()),
        Some(ix) => (fitting.iter())
            .position(|action| same_action(&hits[ix], action))
            .map(|at| start + at),
    };
    hits.splice(start..end, fitting);
}

fn same_action(was: &Hit, now: &Hit) -> bool {
    match (was, now) {
        (Hit::Command(was), Hit::Command(now)) => was == now,
        (Hit::Aside(was), Hit::Aside(now)) => was.user == now.user,
        _ => false,
    }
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

impl SearchOverlay {
    /// Nothing found: where it looked, and searching wider if a filter narrowed it.
    fn render_nothing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let query = ParsedQuery::parse(self.input.read(cx).text());
        let filtered = Filter::ALL.into_iter().any(|f| f.is_set(&query));
        let title = match self.server {
            ServerSearch::Done { .. } => "No matches",
            _ => "No matches on this computer",
        };
        let hint = match (filtered, &self.server) {
            (true, _) => "The filters may leave out what you're looking for.",
            (_, ServerSearch::OnlyHere) => "Everything else is searched once you're connected.",
            _ => "Try fewer or other words.",
        };
        let wider = (filtered && !query.text.is_empty()).then(|| {
            secondary_button("search-wider", "Search without the filters", &t).on_click(
                cx.listener(move |this, _, window, cx| {
                    (this.input).update(cx, |input, cx| input.set_text(query.text.clone(), cx));
                    window.focus(&this.input.focus_handle(cx), cx);
                }),
            )
        });
        empty_state(Icon::Search, title, Some(hint.into()), &t)
            .children(moves_row(wider))
            .id("search-nothing")
            .role(Role::Status)
            .aria_label(title)
    }
}

impl Render for SearchOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let failed = match &self.server {
            _ if self.choosing.is_some() && self.hits.is_empty() => false,
            ServerSearch::Failed(_) => true,
            _ => self.error.is_some() && self.hits.is_empty(),
        };
        let hint = match (&self.server, self.hits.is_empty()) {
            (_, true) if self.choosing.is_some() => {
                self.choosing.map(|filter| filter.nothing().to_owned())
            }
            (ServerSearch::Failed(e), _) => Some(format!("Server search failed: {e}")),
            (_, false) => None,
            (_, true) if self.error.is_some() => self.error.clone(),
            (ServerSearch::Waiting, true) => Some("Searching…".into()),
            (ServerSearch::NotAsked, true) if self.query_len < MIN_QUERY_CHARS => Some(format!(
                "Type at least {MIN_QUERY_CHARS} characters to search messages"
            )),
            (ServerSearch::Done { .. } | ServerSearch::NotAsked | ServerSearch::OnlyHere, true) => {
                None
            }
        };
        // Over what's found: it may be more than fits.
        let only_here = (matches!(self.server, ServerSearch::OnlyHere) && !self.hits.is_empty())
            .then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(2))
                    .py(Theme::space(1))
                    .text_size(px(t.size.small))
                    .child(icon(Icon::Offline, 14.0, c.warning).flex_none())
                    .child(note(ONLY_HERE, &t))
            });
        let nothing = (hint.is_none() && self.hits.is_empty()).then(|| self.render_nothing(cx));
        self.images.set_scale(window.scale_factor());
        self.fetch_pictures(cx);
        let mut rows: Vec<AnyElement> = Vec::with_capacity(self.hits.len());
        let brings_choice = std::mem::take(&mut self.brings_choice);
        for (i, hit) in self.hits.iter().enumerate() {
            let group = match self.at_rest {
                true => Hit::group_at_rest,
                false => Hit::group,
            };
            if let Some(group) = header_above(&self.hits, i, group) {
                let headline = (group == Group::Messages)
                    .then(|| self.headline())
                    .flatten();
                let title = headline.clone().unwrap_or_else(|| group.title().into());
                rows.push(
                    section_label(title, &t)
                        .px(Theme::space(2))
                        .pt(Theme::space(if i == 0 { 1 } else { 3 }))
                        .pb(Theme::space(1))
                        .id(("search-group", i))
                        .when_some(headline, |d, said| politely(d.role(Role::Status), said))
                        .into_any_element(),
                );
            }
            rows.extend(self.channel_heading(i));
            if brings_choice && self.selected == Some(i) {
                // The first one comes with all that's above it.
                let above = usize::from(only_here.is_some()) + rows.len();
                self.scroll.scroll_to_item(if i == 0 { 0 } else { above });
            }
            let row = self
                .hit_row(i, hit)
                .debug_selector(|| format!("hit-{i}"))
                .role(Role::ListItem)
                .aria_selected(Some(i) == self.selected)
                .on_click(cx.listener(move |this, _, _, cx| this.open(i, cx)));
            rows.push(self.comes(hit.said(), row, self.arrivals.of(hit)));
        }
        // The field and the filters under it take Tab; the keys for the list keep working.
        form::trap_focus(div().id("search"), &self.scope)
            .key_context(format!("{KEY_CONTEXT} {}", form::KEY_CONTEXT).as_str())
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
            .rounded(px(t.radius.xl))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .px(Theme::space(4))
                    .py(Theme::space(3))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(t.size.body))
                    .child(self.input.clone())
                    .child(self.render_filters(cx)),
            )
            .child(
                div()
                    .id("search-results")
                    .debug_selector(|| "results".into())
                    .role(Role::List)
                    .aria_label("Results")
                    .flex()
                    .flex_col()
                    .p(Theme::space(2))
                    .children(only_here)
                    .children(rows)
                    .children(nothing)
                    .when_some(hint, |d, h| {
                        let line = match failed {
                            // It may come again after each pause in your typing.
                            true => not_yet(h, &t).text_color(c.muted),
                            false => note(h, &t),
                        };
                        d.child(
                            line.px(Theme::space(3))
                                .py(Theme::space(2))
                                .text_size(px(t.size.small)),
                        )
                    })
                    .scrolls_with(&self.scroll, &t),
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
            id: None,
            author: person("mira"),
            created_at_ms: 0,
            snippet: "zebra".into(),
            in_thread: Some(root),
            event: None,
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
            which: Which::Sent(MessageId::new()),
            target: Target::Local(1),
            author: person("mira"),
            sent_at_ms: 0,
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

    #[gpui::test]
    fn the_buttons_write_filters_and_hits_say_who_where_and_when(cx: &mut gpui::TestAppContext) {
        use crate::a11y_tree;
        use crate::shell_fixture::{message, open, person, seq, workspace};

        let mira = person("Mira");
        let mut home = workspace("Home", yapp_domain::Role::Member, &["general", "design"]);
        home.channels[1].last_read_seq = seq(1);
        let hello = message(home.channels[1].id, 1, &mira, "hello there");
        let mut o = open(cx, vec![home], vec![hello]);
        o.cx.simulate_keystrokes("cmd-k");
        // Tab goes from the field to the buttons and stays in the dialog.
        o.cx.simulate_keystrokes("tab tab");
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        assert_eq!(on.unwrap().label.as_deref(), Some("Filter: In"));
        o.press("enter");
        let tree = a11y_tree::tree(o.cx);
        let results = |tree: &a11y_tree::A11yTree| -> Vec<String> {
            let rows = tree.children_of(tree.labelled("Results")).into_iter();
            rows.filter(|n| n.role == "ListItem")
                .filter_map(|n| n.label.clone())
                .collect()
        };
        assert_eq!(results(&tree), ["#general, Home", "#design, Home"]);
        o.cx.simulate_input("des");
        o.cx.simulate_keystrokes("enter");
        o.cx.simulate_input("hello");
        let tree = a11y_tree::tree(o.cx);
        tree.labelled("Filter: In #design");
        let hit = &results(&tree)[0];
        assert!(hit.starts_with("Mira, "), "{hit}");
        assert!(hit.ends_with(", in #design: hello there"), "{hit}");
    }

    #[gpui::test]
    fn when_a_filter_hides_everything_search_offers_to_drop_it(cx: &mut gpui::TestAppContext) {
        use crate::a11y_tree;
        use crate::shell_fixture::{message, open, person, workspace};

        let home = workspace("Home", yapp_domain::Role::Member, &["general", "design"]);
        let hello = message(home.channels[0].id, 1, &person("Mira"), "hello there");
        let mut o = open(cx, vec![home], vec![hello]);
        o.cx.simulate_keystrokes("cmd-k");
        o.cx.simulate_input("hello in:design");
        let tree = a11y_tree::tree(o.cx);
        let none = "No matches on this computer";
        assert_eq!(tree.buttons_in(none), ["Search without the filters"]);
        // Past the field and the three filters.
        o.cx.simulate_keystrokes("tab tab tab tab");
        o.press("enter");
        let search = o.shell(|s, _, _| s.search_overlay()).expect("open");
        let typed = search.read_with(o.cx, |s, cx| s.input.read(cx).text().to_owned());
        assert_eq!(typed, "hello");
        assert_eq!(
            kinds(&search.read_with(o.cx, |s, _| s.hits.clone())),
            ["hello there"]
        );

        o.cx.simulate_input("zzz");
        assert!(
            a11y_tree::tree(o.cx).buttons_in(none).is_empty(),
            "no filter to drop"
        );
    }

    #[gpui::test]
    fn without_a_connection_search_says_it_only_looked_here_until_there_is_one(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::a11y_tree;
        use crate::shell_fixture::{message, open, person, workspace};

        let home = workspace("Home", yapp_domain::Role::Member, &["general"]);
        let hello = message(home.channels[0].id, 1, &person("Mira"), "hello there");
        let mut o = open(cx, vec![home], vec![hello]);
        let away = ConnectionState::Offline { retry_in_ms: 0 };
        o.shell(|s, _, cx| {
            s.client.pretend_connection(away);
            s.follow_connection(cx);
        });
        o.cx.simulate_keystrokes("cmd-k");
        let says = |o: &mut crate::shell_fixture::Opened| {
            a11y_tree::tree(o.cx).times_said("Only what's on this computer")
        };
        assert_eq!(says(&mut o), 0, "nothing is looked for yet");
        o.cx.simulate_input("hello");
        assert_eq!(says(&mut o), 1);
        o.cx.simulate_input("zzz");
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("Status", "No matches on this computer"));
        assert_eq!(tree.times_said("once you're connected"), 1);

        // Connected again, it asks by itself.
        o.cx.simulate_keystrokes("backspace backspace backspace");
        assert_eq!(says(&mut o), 1);
        o.shell(|s, _, cx| {
            s.client.pretend_online();
            s.follow_connection(cx);
        });
        let search = o.shell(|s, _, _| s.search_overlay()).expect("open");
        let asks = |s: &SearchOverlay, _: &gpui::App| matches!(s.server, ServerSearch::Waiting);
        assert!(search.read_with(o.cx, asks));
        assert_eq!(says(&mut o), 0);
    }

    /// Someone this device never saw a message of is only in the list of people.
    #[gpui::test]
    fn from_someone_picked_searches_by_their_id(cx: &mut gpui::TestAppContext) {
        use crate::shell_fixture::{open, workspace};

        let home = workspace("Home", yapp_domain::Role::Member, &["general"]);
        let mut o = open(cx, vec![home], vec![]);
        o.shell(|s, window, cx| s.toggle_search(window, cx));
        let search = o.shell(|s, _, _| s.search_overlay()).expect("open");
        let mira = person("mira");
        search.update(o.cx, |s, _| {
            s.people = vec![person("tom"), mira.clone()];
            let author = |query| s.scope(&ParsedQuery::parse(query)).author;
            assert_eq!(author("plan from:@Mira"), Some(mira.id));
            assert_eq!(author("plan from:nobody"), None);
            assert_eq!(author("plan"), None);
        });
    }

    #[test]
    fn results_are_grouped_as_people_channels_actions_then_messages() {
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
                "Open settings",
                "New channel",
                "hello"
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
        let headers: Vec<_> = (0..hits.len())
            .map(|i| header_above(&hits, i, Hit::group))
            .collect();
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
        assert_eq!(header_above(&hits, 9, Hit::group), None, "past the end");
    }

    fn kinds(hits: &[Hit]) -> Vec<String> {
        hits.iter()
            .map(|h| match h {
                Hit::Channel(c) => c.label.clone(),
                Hit::Command(c) => c.label().to_owned(),
                Hit::Aside(one) => one.label.clone(),
                Hit::Setting(found) => found.name.to_owned(),
                Hit::Panel(panel) => panel.title.clone(),
                Hit::Running(found) => found.name.to_owned(),
                Hit::Person(p) => p.username.clone(),
                Hit::Choice(c) => c.value.clone(),
                Hit::Message { text, .. } => text.clone(),
            })
            .collect()
    }

    #[test]
    fn the_servers_messages_replace_only_messages() {
        let mut hits = vec![
            Hit::Channel(general()),
            Hit::Command(Command::Settings),
            message("cached"),
        ];
        let mut selected = Some(1);
        take_server_messages(
            &mut hits,
            &mut selected,
            vec![message("from server"), message("and more")],
        );
        assert_eq!(
            kinds(&hits),
            ["# general", "Open settings", "from server", "and more"],
            "in the messages' place, under the actions"
        );
        assert_eq!(selected, Some(1), "still on the action");

        let mut selected = Some(2);
        take_server_messages(&mut hits, &mut selected, vec![]);
        assert_eq!(kinds(&hits), ["# general", "Open settings"]);
        assert_eq!(selected, None, "the message it was on is gone");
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

    #[gpui::test]
    fn the_results_scroll_along_with_the_keys(cx: &mut gpui::TestAppContext) {
        use crate::shell_fixture::{open, workspace};
        let names: Vec<_> = (0..30).map(|i| format!("sound-{i:02}")).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let home = workspace("Home", yapp_domain::Role::Member, &names);
        let mut o = open(cx, vec![home], Vec::new());
        o.shell(|s, window, cx| s.toggle_search(window, cx));
        o.cx.simulate_input("sound");
        o.cx.run_until_parked();
        let count = (0..)
            .take_while(|i| o.cx.debug_bounds(format!("hit-{i}").leak()).is_some())
            .count();
        let mut sees = |i: usize, when: &str| {
            o.cx.run_until_parked();
            let list = o.cx.debug_bounds("results").unwrap();
            let hit = o.cx.debug_bounds(format!("hit-{i}").leak()).unwrap();
            let seen = hit.top() >= list.top() && hit.bottom() <= list.bottom();
            assert_eq!(seen, when != "hidden", "{i} of {count}, {when}");
            o.cx.simulate_keystrokes(match when {
                "up" => "up",
                "last" => "backspace",
                _ => "down",
            });
        };
        sees(count - 1, "hidden");
        for i in 1..count {
            sees(i, "down");
        }
        // From the last it goes on at the first.
        sees(0, "round");
        sees(1, "up");
        sees(0, "up");
        sees(count - 1, "last");
        // Other words find another list, which begins at its top.
        sees(0, "typed");
    }

    #[gpui::test]
    fn a_setting_is_found_and_opens_marked(cx: &mut gpui::TestAppContext) {
        use crate::shell_fixture::{open, workspace};
        let home = workspace("Home", yapp_domain::Role::Member, &["general"]);
        let mut o = open(cx, vec![home], Vec::new());
        o.shell(|s, window, cx| s.toggle_search(window, cx));
        o.cx.simulate_input("dark mode");
        // Under the action that makes it dark at once.
        o.cx.simulate_keystrokes("down");
        o.cx.run_until_parked();
        let tree = crate::a11y_tree::tree(o.cx);
        tree.labelled("Theme, Appearance");
        o.press("enter");
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.modal_is(crate::shell::ModalKind::Settings)));
        assert!(o.shell(|_, _, cx| find::marked("Theme", cx)));
    }

    #[gpui::test]
    fn what_runs_the_place_is_found_by_those_it_is_for(cx: &mut gpui::TestAppContext) {
        use crate::shell_fixture::{open, workspace};
        use yapp_domain::Role;
        let found = |cx: &mut gpui::TestAppContext, role, has_all: bool, typed: &str| {
            let mut o = open(cx, vec![workspace("Home", role, &["general"])], Vec::new());
            o.shell(|s, window, cx| {
                let (id, me) = (s.workspaces[0].id, s.workspaces[0].standing);
                if has_all {
                    s.client.pretend_all_to_run(id, me);
                }
                s.toggle_search(window, cx)
            });
            o.cx.simulate_input(typed);
            o.cx.run_until_parked();
            let tree = crate::a11y_tree::tree(o.cx);
            let labels = tree.nodes.iter().filter_map(|n| n.label.clone());
            let ours = ["Bans", "Webhooks", "Roles", "Word filter, Held"];
            let labels: Vec<_> = labels.filter(|l| ours.contains(&l.as_str())).collect();
            o.press("enter");
            o.cx.run_until_parked();
            (labels, o.shell(|s, _, _| s.run_panel().is_some()))
        };
        let (owner, member) = (Role::Owner, Role::Member);
        assert_eq!(
            found(cx, owner, true, "banned"),
            (vec!["Bans".into()], true)
        );
        assert_eq!(found(cx, member, true, "banned"), (vec![], false));
        assert_eq!(found(cx, owner, false, "webhooks").0, Vec::<String>::new());
        assert_eq!(
            found(cx, owner, true, "webhooks"),
            (vec!["Webhooks".into()], true)
        );
        assert_eq!(
            found(cx, owner, true, "swear"),
            (vec!["Word filter, Held".into()], true)
        );
    }
}
