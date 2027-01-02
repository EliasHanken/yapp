//! The card in a bot's message: its nodes one under another (`app_nodes.rs`), and the charts and
//! rows that panels have (`panels/chart.rs`, `panels/rows.rs`). One that's long or high is folded,
//! with a button to see the rest where it is.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_domain::ChannelId;
use yapp_protocol::widgets::WidgetNode;

use crate::app_nodes::{CARD_HEIGHT, Place, cut_off};
use crate::composer::ComposeTarget;
use crate::list_scroll::hold_place;
use crate::panels::{ChartAt, ChartOn, ChartStop, settle_stops};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::ghost_button;

/// The widest a card gets, as a poll's.
const CARD_WIDTH: f32 = 420.0;
/// Of a list with more rows than [`FOLDED_FROM`] the first few show. Never one less than all: the
/// button takes a row's room.
const FOLDED_ROWS: usize = 5;
const FOLDED_FROM: usize = FOLDED_ROWS + 1;

/// Which card: a thread's first message can be on screen twice, each as wide as its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CardAt {
    pub pane: ComposeTarget,
    /// The message's local id.
    pub message: i64,
}

impl CardAt {
    /// The start of its elements' ids.
    pub(crate) fn key(self) -> String {
        Place::Card {
            message: self.message,
        }
        .key()
    }
}

/// What a card keeps between draws.
#[derive(Default)]
pub(crate) struct CardState {
    /// The reader wants to see it whole.
    whole: bool,
    /// It's higher than [`CARD_HEIGHT`].
    tall: bool,
    /// How wide its nodes were laid out, once they were.
    room: Option<Pixels>,
    /// Where they were laid out, the part that's cut off included.
    laid: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) charts: Vec<ChartStop>,
}

impl CardState {
    /// Whether the keys can come to its `n`th chart: not to one that's cut off.
    fn shows_chart(&self, n: usize) -> bool {
        let cut = self.laid.get().top() + px(CARD_HEIGHT);
        self.whole || self.charts.get(n).is_some_and(|stop| stop.is_above(cut))
    }
}

impl Shell {
    /// A bot's card under its text: one group to a screen reader, which says all of it.
    pub(crate) fn render_card(
        &mut self,
        at: CardAt,
        channel: ChannelId,
        content: &[WidgetNode],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let card = self.nodes.cards.entry(at).or_default();
        let lost_keys = settle_stops(&mut card.charts, content, window, cx);
        let (whole, tall, laid) = (card.whole, card.tall, card.laid.clone());
        let drawn_for = card.room;
        if lost_keys {
            self.go_to_rows(at.pane, window, cx);
        }
        let nodes = self.card_nodes(at, channel, content, window, cx);
        let said = self.node_reader(channel).spoken(content);
        let shell = cx.weak_entity();
        let nodes = cut_off(nodes, whole, move |bounds, cx| {
            laid.set(bounds);
            let (now_tall, room) = (bounds.size.height > px(CARD_HEIGHT), bounds.size.width);
            let as_wide = drawn_for.is_some_and(|was| (was - room).abs() < px(1.0));
            if now_tall == tall && as_wide {
                return;
            }
            // The next frame draws the button, or no longer does, and what's as wide as it can be.
            let shell = shell.clone();
            cx.defer(move |cx| {
                let _ = shell.update(cx, |s, cx| {
                    let card = s.nodes.cards.entry(at).or_default();
                    (card.tall, card.room) = (now_tall, Some(room));
                    cx.notify();
                });
            });
        });
        let folded = folds(content);
        let more = (tall || folded.is_some()).then(|| {
            let label = match folded {
                _ if whole => "Show less".to_owned(),
                Some(Folded::One(rows)) => format!("Show all {rows}"),
                Some(Folded::Several) | None => "Show all".to_owned(),
            };
            let id = SharedString::from(format!("{}-more", at.key()));
            let selector = id.clone();
            div().flex().child(
                ghost_button(id, label, &t)
                    .debug_selector(move || selector.to_string())
                    .aria_expanded(whole)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Not the row's own click.
                        cx.stop_propagation();
                        let card = this.nodes.cards.entry(at).or_default();
                        card.whole = !card.whole;
                        if let Some(list) = this.list_of(at.pane) {
                            hold_place(&list.state);
                        }
                        cx.notify();
                    })),
            )
        });
        let id = SharedString::from(at.key());
        let selector = id.clone();
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::Group)
            .aria_label(SharedString::from(said))
            .w_full()
            .max_w(px(CARD_WIDTH))
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .text_size(px(t.size.small))
            .child(nodes)
            .children(more)
            .into_any_element()
    }

    fn card_nodes(
        &mut self,
        at: CardAt,
        channel: ChannelId,
        content: &[WidgetNode],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let place = Place::Card {
            message: at.message,
        };
        let card = self.nodes.cards.get(&at);
        let whole = card.is_some_and(|card| card.whole);
        let widest = px(CARD_WIDTH) - Theme::space(3) * 2.0;
        let room = f32::from(card.and_then(|card| card.room).unwrap_or(widest));
        let ground = self.theme.colors.panel;
        let (mut keys, mut lists, mut charts) = (0, 0, 0);
        let mut out = Vec::with_capacity(content.len());
        for node in content {
            match node {
                // For an app that can't draw what comes next.
                node if node.stands_in() => {}
                WidgetNode::Rows { rows } => {
                    let shown = match !whole && rows.len() > FOLDED_FROM {
                        true => &rows[..FOLDED_ROWS],
                        false => rows,
                    };
                    let key = format!("{}-{lists}", at.key());
                    out.push(self.render_card_rows(channel, &key, shown, room, window, cx));
                    lists += 1;
                }
                WidgetNode::Chart(chart) => {
                    let card = self.nodes.cards.get(&at);
                    let on = ChartOn {
                        at: ChartAt::Card(at, charts),
                        room,
                        ground,
                        reachable: card.is_some_and(|card| card.shows_chart(charts)),
                    };
                    out.push(self.render_chart(channel, on, chart, window, cx));
                    charts += 1;
                }
                node => {
                    let node = std::slice::from_ref(node);
                    out.extend(self.render_nodes(channel, place, &mut keys, node, cx));
                }
            }
        }
        out
    }
}

/// The lists of a card that are folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Folded {
    /// One, with so many rows.
    One(usize),
    Several,
}

fn folds(content: &[WidgetNode]) -> Option<Folded> {
    let mut long = content.iter().filter_map(|node| match node {
        WidgetNode::Rows { rows } if rows.len() > FOLDED_FROM => Some(rows.len()),
        _ => None,
    });
    match (long.next()?, long.next()) {
        (rows, None) => Some(Folded::One(rows)),
        _ => Some(Folded::Several),
    }
}

#[cfg(test)]
mod tests;
