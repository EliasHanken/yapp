//! ⌘K / Ctrl+K search overlay: channels by name, plus local message search.

use std::ops::Range;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Subscription, Window, actions, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::ChannelId;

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

#[derive(Clone)]
enum Hit {
    Channel(ChannelEntry),
    Message {
        channel: ChannelEntry,
        local_id: i64,
        snippet: String,
    },
}

pub enum SearchEvent {
    Open {
        channel: ChannelId,
        local_id: Option<i64>,
    },
    Dismiss,
}

pub struct SearchOverlay {
    input: Entity<TextInput>,
    client: ClientHandle,
    channels: Vec<ChannelEntry>,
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
        channels: Vec<ChannelEntry>,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(
                "Search channels and messages",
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
            channels,
            hits: Vec::new(),
            selected: 0,
            error: None,
            query_len: 0,
            theme,
            _subs: subs,
        };
        this.update_query(cx);
        this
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
        self.error = None;
        if self.query_len >= MIN_QUERY_CHARS {
            match self.client.search(&query, MAX_MESSAGES) {
                Ok(found) => hits.extend(found.into_iter().filter_map(|h| {
                    let channel = self.channels.iter().find(|c| c.id == h.channel_id)?.clone();
                    Some(Hit::Message {
                        channel,
                        local_id: h.local_id,
                        snippet: h.snippet,
                    })
                })),
                Err(e) => self.error = Some(format!("Search failed: {e}")),
            }
        }
        self.hits = hits;
        self.selected = 0;
        cx.notify();
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(ix) else { return };
        cx.emit(match hit {
            Hit::Channel(c) => SearchEvent::Open {
                channel: c.id,
                local_id: None,
            },
            Hit::Message {
                channel, local_id, ..
            } => SearchEvent::Open {
                channel: channel.id,
                local_id: Some(*local_id),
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
        let hint = if self.hits.is_empty() {
            Some(if let Some(e) = &self.error {
                e.clone()
            } else if self.query_len < MIN_QUERY_CHARS {
                format!("Type at least {MIN_QUERY_CHARS} characters to search messages")
            } else {
                "No matches in cached messages".into()
            })
        } else {
            None
        };
        let rows = self.hits.iter().enumerate().map(|(i, hit)| {
            let selected = i == self.selected;
            let (title, detail): (SharedString, Option<StyledText>) = match hit {
                Hit::Channel(ch) => (
                    ch.label.clone().into(),
                    Some(StyledText::new(ch.context.clone())),
                ),
                Hit::Message {
                    channel, snippet, ..
                } => {
                    let (text, range) = parse_snippet(snippet);
                    let styled =
                        StyledText::new(text.replace('\n', " ")).with_highlights(range.map(|r| {
                            (
                                r,
                                HighlightStyle {
                                    color: Some(c.accent),
                                    font_weight: Some(FontWeight::SEMIBOLD),
                                    ..Default::default()
                                },
                            )
                        }));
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

#[cfg(test)]
mod tests {
    use super::*;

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
