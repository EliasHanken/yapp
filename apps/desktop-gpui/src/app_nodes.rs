//! What a bot shows as a tree of nodes, drawn by us, in our style: a widget in the
//! Details panel and a card in a message share this code. Nothing is fetched from the bot
//! and nothing it sends is markup: text is text. `people` and `channel` come as ids, and
//! what's drawn for them is only what this app already holds for its reader
//! ([`yapp_client_core::cards::Reader`]).

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px, relative,
};
use time::OffsetDateTime;
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::cards::{self, NO_CHANNEL, Reader};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::UserDto;
use yapp_protocol::widgets::{WidgetDto, WidgetNode};

use crate::icons::icon;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// A person's picture in a `people` node.
const PICTURE: f32 = 18.0;
/// The longest a name gets there before it's cut.
const NAME_WIDTH: f32 = 140.0;
/// How wide the labels before a time or people are at least, so they line up.
const LABEL_WIDTH: f32 = 48.0;

/// Where nodes are drawn.
#[derive(Clone, Copy)]
pub(crate) enum Place<'a> {
    /// The `n`th widget of the open channel's Details panel.
    Widget { n: usize, widget: &'a WidgetDto },
    /// The card in the message with this local id.
    Card { message: i64 },
}

impl Place<'_> {
    /// The start of its elements' ids.
    pub(crate) fn key(&self) -> String {
        match self {
            Place::Widget { n, .. } => format!("widget-{n}"),
            Place::Card { message } => format!("card-{message}"),
        }
    }
}

/// What drawing nodes keeps between frames.
#[derive(Default)]
pub(crate) struct NodeState {
    /// People a card named whom we didn't know, asked about since the list was fetched:
    /// asking again for the same ones would change nothing.
    asked: HashSet<(ChannelId, UserId)>,
    /// A `time` was drawn since the clock last ticked.
    time_drawn: bool,
    clock_runs: bool,
}

impl Shell {
    /// What the reader of `channel`'s cards may be shown.
    pub(crate) fn node_reader(&self, channel: ChannelId) -> Reader<'_> {
        let workspace = self
            .workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel));
        Reader {
            people: self.channel_people.get(&channel).map(Vec::as_slice),
            channels: workspace.map_or(&[], |w| w.channels.as_slice()),
            now: OffsetDateTime::now_utc(),
            zone: &self.tz,
        }
    }

    /// `nodes`, one element each, in `channel`; `keys` numbers those with an id.
    pub(crate) fn render_nodes(
        &mut self,
        channel: ChannelId,
        place: Place<'_>,
        keys: &mut usize,
        nodes: &[WidgetNode],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let mut out = Vec::with_capacity(nodes.len());
        for node in nodes {
            *keys += 1;
            let id = SharedString::from(format!("{}-{keys}", place.key()));
            let element = match node {
                WidgetNode::Heading { text } => div()
                    .text_size(px(t.size.body))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(text.clone())
                    .into_any_element(),
                WidgetNode::Text { text } => div()
                    .flex()
                    .flex_col()
                    .children(text.split('\n').map(|line| div().child(line.to_owned())))
                    .into_any_element(),
                WidgetNode::List { items } => {
                    let items = self.render_nodes(channel, place, keys, items, cx);
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(items.into_iter().map(|item| {
                            div()
                                .flex()
                                .gap(Theme::space(1))
                                .child(div().text_color(c.muted).child("•"))
                                .child(div().flex_1().min_w_0().child(item))
                        }))
                        .into_any_element()
                }
                WidgetNode::KeyValue { rows } => div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rows.iter().map(|row| {
                        div()
                            .flex()
                            .justify_between()
                            .gap(Theme::space(2))
                            .child(div().text_color(c.muted).child(row.key.clone()))
                            .child(div().min_w_0().child(row.value.clone()))
                    }))
                    .into_any_element(),
                WidgetNode::Progress { label, value, max } => {
                    progress(label.clone().unwrap_or_default(), *value, *max, &t)
                }
                WidgetNode::Button {
                    custom_id,
                    label,
                    style,
                } => match place {
                    Place::Widget { widget, .. } => {
                        self.render_widget_button(channel, id, widget, custom_id, label, *style, cx)
                    }
                    // A card holds none (its message does), whatever a newer server lets by.
                    Place::Card { .. } => continue,
                },
                WidgetNode::Divider => div().h(px(1.0)).w_full().bg(c.line).into_any_element(),
                WidgetNode::Time { label, at } => {
                    self.keep_times_fresh(cx);
                    let said = self.node_reader(channel).moment(*at);
                    labelled(label.as_deref(), div().child(said), &t)
                }
                WidgetNode::People { label, ids } => {
                    let people = self.render_people_node(channel, ids, cx);
                    labelled(label.as_deref(), people, &t)
                }
                WidgetNode::Channel { id: to } => self.render_way_in(channel, id, *to, cx),
                // Kinds this build doesn't know: left out.
                WidgetNode::Unknown(_) => continue,
            };
            out.push(element);
        }
        out
    }

    /// Pictures and names of those of `ids` who can read `channel`, and a count of the
    /// rest.
    fn render_people_node(
        &mut self,
        channel: ChannelId,
        ids: &[UserId],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let c = self.theme.colors;
        let (people, rest): (Vec<UserDto>, _) = {
            let group = self.node_reader(channel).group(ids);
            (group.shown.into_iter().cloned().collect(), group.rest)
        };
        self.ask_who_they_are(channel, ids, cx);
        let shown: Vec<AnyElement> = people
            .iter()
            .map(|person| {
                let picture = self.render_avatar(person, PICTURE, cx);
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .child(picture)
                    .child(
                        div()
                            .max_w(px(NAME_WIDTH))
                            .truncate()
                            .child(cards::name(person).to_owned()),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(Theme::space(3))
            .gap_y(Theme::space(1))
            .children(shown)
            .children(rest.map(|rest| div().text_color(c.muted).child(rest)))
    }

    /// A button into channel `to` if this reader has it; otherwise only that there is one.
    fn render_way_in(
        &self,
        from: ChannelId,
        id: SharedString,
        to: ChannelId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Some(channel) = self.node_reader(from).channel(to) else {
            return div()
                .text_color(c.muted)
                .child(NO_CHANNEL)
                .into_any_element();
        };
        div()
            .flex()
            .child(
                way_in(id, channel, &t).on_click(cx.listener(move |this, _, _, cx| {
                    // Not the row's own click, which takes the keyboard to the row.
                    cx.stop_propagation();
                    this.select_channel(to, cx);
                })),
            )
            .into_any_element()
    }

    /// Fetch who can read `channel` again if `ids` name someone we don't know there: they
    /// may have joined since. Once for each, so an id that's nobody doesn't ask forever.
    fn ask_who_they_are(&mut self, channel: ChannelId, ids: &[UserId], cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let mut news = false;
        for id in self.node_reader(channel).unknown(ids) {
            news |= self.nodes.asked.insert((channel, id));
        }
        if news {
            self.load_channel_people(channel, cx);
        }
    }

    /// Who can read a channel may have changed: ask again, so a card doesn't name someone
    /// who left.
    pub(crate) fn channel_people_changed(&mut self, cx: &mut Context<Self>) {
        self.nodes.asked.clear();
        if let Some(channel) = self.channel {
            self.load_channel_people(channel, cx);
        }
    }

    /// Redraw as each minute starts, for as long as a `time` is on screen.
    fn keep_times_fresh(&mut self, cx: &mut Context<Self>) {
        self.nodes.time_drawn = true;
        if self.nodes.clock_runs || self.fixture {
            return;
        }
        self.nodes.clock_runs = true;
        cx.spawn(async move |this, cx| {
            loop {
                let left = 60 - u64::from(OffsetDateTime::now_utc().second()).min(59);
                cx.background_executor()
                    .timer(Duration::from_secs(left))
                    .await;
                let again = this.update(cx, |s, cx| {
                    s.nodes.clock_runs = std::mem::take(&mut s.nodes.time_drawn);
                    if s.nodes.clock_runs {
                        cx.notify();
                    }
                    s.nodes.clock_runs
                });
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }
}

/// `label` in the muted ink before `what`, if there is one.
fn labelled(label: Option<&str>, what: gpui::Div, t: &Theme) -> AnyElement {
    let Some(label) = label else {
        return what.into_any_element();
    };
    div()
        .flex()
        .items_baseline()
        .gap(Theme::space(2))
        .child(
            div()
                .flex_none()
                .min_w(px(LABEL_WIDTH))
                .max_w(relative(0.5))
                .text_color(t.colors.muted)
                .child(label.to_owned()),
        )
        .child(what.flex_1().min_w_0())
        .into_any_element()
}

/// A bar as far as `value` of `max`, its label and both numbers above it.
fn progress(label: String, value: u32, max: u32, t: &Theme) -> AnyElement {
    let c = t.colors;
    let share = if max == 0 {
        0.0
    } else {
        (value as f32 / max as f32).clamp(0.0, 1.0)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .justify_between()
                .text_color(c.muted)
                .child(label)
                .child(format!("{value} / {max}")),
        )
        .child(
            div()
                .h(px(6.0))
                .w_full()
                .rounded(px(3.0))
                .bg(c.hover)
                .child(
                    div()
                        .h_full()
                        .w(relative(share))
                        .rounded(px(3.0))
                        .bg(c.accent),
                ),
        )
        .into_any_element()
}

/// The button that opens `channel`: its icon and name.
fn way_in(id: SharedString, channel: &ChannelSummary, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Open {}", channel.name)))
        .map(reachable)
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .max_w_full()
        .h(px(26.0))
        .px(Theme::space(2))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(c.line)
        .bg(c.bg)
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(icon(crate::voice::channel_icon(channel), 14.0, c.muted))
        .child(div().min_w_0().truncate().child(channel.name.clone()))
}
