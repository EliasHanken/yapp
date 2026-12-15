//! ⌘K / Ctrl+K search overlay: channels by name, people and actions (`palette`), and
//! messages. Cached messages match at once as you type; once you pause, the server's
//! search (every channel you can read) replaces them while online.

use std::ops::Range;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Subscription, Task, Window, actions, div,
    prelude::FluentBuilder, px,
};
use std::time::Duration;

use yapp_client_core::{ClientHandle, ConnectionState, ParsedQuery, SearchScope};
use yapp_domain::{ChannelId, MessageId, Seq, UserId};
use yapp_protocol::http::UserDto;

use crate::palette::{self, Command};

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
}

/// Where a message hit is: cached here, or only on the server (loaded on opening).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Local(i64),
    Remote { message: MessageId, seq: Seq },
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
    channels: Vec<ChannelEntry>,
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
            channels,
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
        let in_voice = self.client.my_voice_channel().is_some();
        hits.extend(
            palette::commands(&query, in_voice)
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
                        target: Target::Local(h.local_id),
                        text,
                        highlight,
                    })
                })),
                Err(e) => self.error = Some(format!("Search failed: {e}")),
            }
        }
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
                                // A reply only in a thread can't be opened in place yet.
                                let seq = m.seq?;
                                let (text, highlight) = excerpt(&m.body, &words);
                                Some(Hit::Message {
                                    channel,
                                    target: Target::Remote { message: m.id, seq },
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

/// Put the server's message hits in place of the cached ones, keeping every other hit,
/// and the selection unless it was on a message.
fn take_server_messages(hits: &mut Vec<Hit>, selected: &mut usize, found: Vec<Hit>) {
    let is_message = |h: &Hit| matches!(h, Hit::Message { .. });
    if hits.get(*selected).is_none_or(is_message) {
        *selected = 0;
    }
    hits.retain(|h| !is_message(h));
    hits.extend(found);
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let rows = self.hits.iter().enumerate().map(|(i, hit)| {
            let selected = i == self.selected;
            let (title, detail): (SharedString, Option<StyledText>) = match hit {
                Hit::Channel(ch) => (
                    ch.label.clone().into(),
                    Some(StyledText::new(ch.context.clone())),
                ),
                Hit::Command(command) => (command.label().into(), Some(StyledText::new("Action"))),
                Hit::Person(person) => (
                    person.display_name.clone().into(),
                    Some(StyledText::new(format!(
                        "@{} · Conversation",
                        person.username
                    ))),
                ),
                Hit::Message {
                    channel,
                    text,
                    highlight,
                    ..
                } => {
                    let styled = StyledText::new(text.replace('\n', " ")).with_highlights(
                        highlight.clone().map(|r| {
                            (
                                r,
                                HighlightStyle {
                                    color: Some(c.accent),
                                    font_weight: Some(FontWeight::SEMIBOLD),
                                    ..Default::default()
                                },
                            )
                        }),
                    );
                    (channel.label.clone().into(), Some(styled))
                }
            };
            div()
                .id(("search-hit", i))
                .role(Role::ListItem)
                .aria_label(title.clone())
                .px(Theme::space(3))
                .py(Theme::space(2))
                .rounded(px(t.radius.sm))
                .when(selected, |d| d.bg(c.surface_hover))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.open(i, cx)))
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .when_some(detail, |d, text| {
                    d.child(
                        div()
                            .text_size(px(t.size.small))
                            .text_color(c.ink_muted)
                            .overflow_hidden()
                            .max_h(px(t.size.small * 2.9))
                            .child(text),
                    )
                })
        });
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
            .bg(c.surface_base)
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
                                .text_color(c.ink_muted)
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

    fn message(text: &str) -> Hit {
        Hit::Message {
            channel: ChannelEntry {
                id: ChannelId::new(),
                label: "# general".into(),
                context: "Acme".into(),
            },
            target: Target::Local(1),
            text: text.into(),
            highlight: None,
        }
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
        let mut hits = vec![Hit::Command(Command::Settings), message("cached")];
        let mut selected = 0;
        take_server_messages(&mut hits, &mut selected, vec![message("from server")]);
        assert_eq!(kinds(&hits), ["Open settings", "from server"]);
        assert_eq!(selected, 0, "still on the action");

        let mut selected = 1;
        take_server_messages(&mut hits, &mut selected, vec![]);
        assert_eq!(kinds(&hits), ["Open settings"]);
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
