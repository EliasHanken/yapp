//! What a bot shows as a tree of nodes, drawn by us, in our style: a widget in the
//! Details panel, a card in a message and a panel's page share this code. Nothing is fetched from the bot
//! and nothing it sends is markup: text is text. `people` and `channel` come as ids, and
//! what's drawn for them is only what this app already holds for its reader
//! ([`yapp_client_core::cards::Reader`]).

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, relative,
};
use time::OffsetDateTime;
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::cards::{self, NO_CHANNEL, Reader};
use yapp_client_core::interactions::WidgetButton;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::PanelDto;
use yapp_protocol::widgets::{KeyValueRow, WidgetDto, WidgetNode};

use crate::app_widgets::{BotButton, Reach};
use crate::icons::icon;
use crate::message_card::{CardAt, CardState};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// A person's picture in a `people` node.
const PICTURE: f32 = 18.0;
/// The longest a name gets there before it's cut.
const NAME_WIDTH: f32 = 140.0;
/// The highest a card gets before the rest waits behind "Show all": about half of a window's
/// height.
pub(crate) const CARD_HEIGHT: f32 = 400.0;
/// How wide the labels before a time or people are at least, so they line up.
const LABEL_WIDTH: f32 = 48.0;

/// Where nodes are drawn.
#[derive(Clone, Copy)]
pub(crate) enum Place<'a> {
    /// The `n`th widget of the open channel's Details panel.
    Widget { n: usize, widget: &'a WidgetDto },
    /// The card in the message with this local id.
    Card { message: i64 },
    /// The open panel's page. While `off`line its buttons don't work.
    Panel { panel: &'a PanelDto, off: bool },
}

impl Place<'_> {
    /// The start of its elements' ids.
    pub(crate) fn key(&self) -> String {
        match self {
            Place::Widget { n, .. } => format!("widget-{n}"),
            Place::Card { message } => format!("card-{message}"),
            Place::Panel { .. } => "panel".to_owned(),
        }
    }
}

/// What drawing nodes keeps between frames.
#[derive(Default)]
pub(crate) struct NodeState {
    pub(crate) cards: HashMap<CardAt, CardState>,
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
            you: self.client.user_id(),
            now: OffsetDateTime::now_utc(),
            ahead: self.server_ahead(),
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
                WidgetNode::Text { text, small, .. } => div()
                    .flex()
                    .flex_col()
                    .when(*small, |d| {
                        d.text_size(px(t.size.small)).text_color(c.muted)
                    })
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
                WidgetNode::KeyValue { rows } => key_value(rows, &t),
                WidgetNode::Progress { label, value, max } => {
                    progress(label.clone().unwrap_or_default(), *value, *max, &t)
                }
                WidgetNode::Button {
                    custom_id,
                    label,
                    style,
                } => {
                    let (id, installation, widget, bot, off) = match place {
                        Place::Widget { widget, .. } => {
                            let (installation, bot) = (widget.installation_id, &widget.bot);
                            (id, installation, &widget.widget_id, bot, false)
                        }
                        // Named for what it does, so the keys stay on it when the page changes.
                        Place::Panel { panel, off } => {
                            let id = SharedString::from(format!("panel-button-{custom_id}"));
                            let (installation, bot) = (panel.installation_id, &panel.bot);
                            (id, installation, &panel.panel_id, bot, off)
                        }
                        // A card holds none (its message does), whatever a newer server
                        // lets by.
                        Place::Card { .. } => continue,
                    };
                    let button = BotButton {
                        id,
                        at: WidgetButton {
                            channel,
                            installation,
                            widget: widget.clone(),
                            custom_id: custom_id.clone(),
                            row: None,
                        },
                        bot,
                        label,
                        row: None,
                        style: *style,
                        on: false,
                        off,
                        reach: Reach::Tab,
                    };
                    self.render_bot_button(button, cx)
                }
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
                // A page and a card draw their own (`panels/rows.rs`, `message_card.rs`).
                // Elsewhere there are none, whatever a newer server lets by.
                WidgetNode::Rows { .. } | WidgetNode::Lines { .. } | WidgetNode::Chart(_) => {
                    continue;
                }
                // A panel says that there's something (`panels/drawing.rs`); elsewhere it's
                // left out.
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
    /// may have joined since.
    pub(crate) fn ask_who_they_are(
        &mut self,
        channel: ChannelId,
        ids: &[UserId],
        cx: &mut Context<Self>,
    ) {
        let unknown = self.node_reader(channel).unknown(ids);
        self.unknown_people_named(channel, &unknown, cx);
    }

    /// Redraw as each minute starts, for as long as a `time` is on screen.
    pub(crate) fn keep_times_fresh(&mut self, cx: &mut Context<Self>) {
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

/// Rows of a name, at most half the width, and its value in what's left.
fn key_value(rows: &[KeyValueRow], t: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(rows.iter().map(|row| {
            div()
                .flex()
                .justify_between()
                .gap(Theme::space(2))
                .child(
                    div()
                        .flex_none()
                        .max_w(relative(0.5))
                        .text_color(t.colors.muted)
                        .child(row.key.clone()),
                )
                .child(div().min_w_0().child(row.value.clone()))
        }))
        .into_any_element()
}

/// `nodes` one under another, cut off at [`CARD_HEIGHT`] unless `whole`. `measured` hears
/// where they are altogether, each time they're laid out.
pub(crate) fn cut_off(
    nodes: Vec<AnyElement>,
    whole: bool,
    measured: impl Fn(Bounds<Pixels>, &mut App) + 'static,
) -> gpui::Div {
    div()
        .when(!whole, |d| d.max_h(px(CARD_HEIGHT)).overflow_hidden())
        .on_children_prepainted(move |bounds, _, cx| {
            if let Some(all) = bounds.first() {
                measured(*all, cx);
            }
        })
        .child(div().flex().flex_col().gap(Theme::space(2)).children(nodes))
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
                .gap(Theme::space(2))
                .text_color(c.muted)
                .child(div().min_w_0().child(label))
                .child(
                    div()
                        .flex_none()
                        .debug_selector(|| "progress-numbers".to_owned())
                        .child(format!("{value} / {max}")),
                ),
        )
        .child(bar(share, c.accent, t))
        .into_any_element()
}

/// A bar filled as far as `share` of it, in the colour `fill`.
pub(crate) fn bar(share: f32, fill: gpui::Hsla, t: &Theme) -> gpui::Div {
    let full = div().debug_selector(|| "bar-full".into());
    let full = full.h_full().w(relative(share)).rounded(px(3.0));
    div()
        .h(px(6.0))
        .w_full()
        .rounded(px(3.0))
        .bg(t.colors.selected)
        .child(full.bg(fill))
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    use gpui::{Render, TestAppContext, Window};

    /// Inside a card in the channel, and in a narrow thread panel.
    const WIDTHS: [f32; 2] = [394.0, 220.0];
    /// About the height of a line of small text, with room to spare.
    const LINE: f32 = 24.0;

    type Build = Box<dyn Fn(&Theme) -> AnyElement>;

    /// Something laid out this wide.
    struct Sheet {
        width: f32,
        build: Build,
    }

    impl Render for Sheet {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div().child(
                div()
                    .w(px(self.width))
                    .text_size(px(t.size.small))
                    .debug_selector(|| "sheet".to_owned())
                    .child((self.build)(&t)),
            )
        }
    }

    /// How high `build` is at `width`, and whether `part` of it stays within that width.
    fn lay_out(
        cx: &mut TestAppContext,
        width: f32,
        part: Option<&'static str>,
        build: Build,
    ) -> (f32, bool) {
        let (_, cx) = cx.add_window_view(|_, _| Sheet { width, build });
        cx.run_until_parked();
        let sheet = cx.debug_bounds("sheet").expect("drawn");
        let inside = part.is_none_or(|part| {
            let part = cx.debug_bounds(part).expect("drawn");
            part.size.width > px(0.) && part.right() <= sheet.right()
        });
        (f32::from(sheet.size.height), inside)
    }

    fn longest_rows(n: usize) -> Vec<KeyValueRow> {
        let row = KeyValueRow {
            key: "k".repeat(80),
            value: "v".repeat(200),
        };
        vec![row; n]
    }

    #[gpui::test]
    fn a_long_name_leaves_its_value_room(cx: &mut TestAppContext) {
        for width in WIDTHS {
            let (height, _) = lay_out(
                cx,
                width,
                None,
                Box::new(|t| key_value(&longest_rows(1), t)),
            );
            // Half the width each: the value takes as many lines as it needs there.
            let lines = (200.0 / (width / 2.0 / 13.0)).ceil();
            assert!(height <= lines * LINE, "{height} px at {width}");
        }
    }

    #[gpui::test]
    fn a_long_label_leaves_the_bars_numbers_in_view(cx: &mut TestAppContext) {
        for width in WIDTHS {
            let bar: Build = Box::new(|t| progress("l".repeat(80), 999_999, 1_000_000, t));
            let (_, inside) = lay_out(cx, width, Some("progress-numbers"), bar);
            assert!(inside, "at {width}");
        }
    }

    /// Whatever a server lets through, a card takes no more than its share.
    #[gpui::test]
    fn a_card_is_cut_off_until_shown_whole(cx: &mut TestAppContext) {
        for width in WIDTHS {
            let all = Rc::new(Cell::new(0.0));
            let card = |whole: bool| -> Build {
                let all = all.clone();
                Box::new(move |t| {
                    let all = all.clone();
                    let nodes = vec![key_value(&longest_rows(40), t)];
                    cut_off(nodes, whole, move |at, _| {
                        all.set(f32::from(at.size.height))
                    })
                    .into_any_element()
                })
            };
            let (cut, _) = lay_out(cx, width, None, card(false));
            assert_eq!(cut, CARD_HEIGHT, "at {width}");
            assert!(all.get() > CARD_HEIGHT, "knows there is more");
            let (whole, _) = lay_out(cx, width, None, card(true));
            assert_eq!(whole, all.get());
        }
    }

    #[gpui::test]
    fn a_small_card_is_as_high_as_what_it_says(cx: &mut TestAppContext) {
        let small: Build = Box::new(|t| {
            cut_off(vec![progress("Players".into(), 3, 5, t)], false, |_, _| ()).into_any_element()
        });
        let (height, _) = lay_out(cx, WIDTHS[0], None, small);
        assert!(height > 0.0 && height < 3.0 * LINE, "{height}");
    }
}
