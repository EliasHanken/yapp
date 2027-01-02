//! A card under a message's text: a time, a progress bar, who's in, a way into a channel.
//! The app draws it in its own style, and each reader sees times in their own zone.
//!
//! ```
//! # use yapp_bot::{Card, Message};
//! # let (starts, ada, bo) = (time::OffsetDateTime::now_utc(), yapp_bot::types::UserId::new(), yapp_bot::types::UserId::new());
//! let message = Message::text("Who's in for Valorant? Starts at 20:00 UTC, 2 of 5 so far.")
//!     .card(
//!         Card::new()
//!             .time("Starts", starts)
//!             .progress("Players", 2, 5)
//!             .people("In", [ada, bo]),
//!     )
//!     .primary("in", "In")
//!     .button("cant", "Can't");
//! ```
//!
//! To change one, build the message again and send it to [`crate::Interaction::update`]
//! (from its own button) or [`crate::Client::edit`]: it changes in place, and marks
//! nothing unread.
//!
//! - **Say it in the text too.** The text always shows above the card, and it's all that
//!   search, notifications and older apps have.
//! - **Buttons go beside the card**, on the message, so every app shows them.
//! - **Charts and rows** are a panel's ([`crate::panel`]), and look the same here. An older app
//!   shows a sentence in their place, which the server writes from their numbers.
//! - **An older server** knows no cards, or none with charts and rows: the client leaves out
//!   what it doesn't know and sends the rest.

mod results;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::widgets::{KeyValueRow, WidgetNode};

pub use self::results::TestRun;
use crate::panel::{Chart, Point, Row};

/// What a card shows, top to bottom. The server takes at most 40 nodes (rows and items
/// included), 3,500 characters, 40 lines besides those of [`Self::rows`], 30 such rows, one
/// chart, and 50 people in a group, 100 in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    content: Vec<WidgetNode>,
}

impl Card {
    pub fn new() -> Card {
        Card::default()
    }

    /// A short title for what follows.
    pub fn heading(self, text: impl Into<String>) -> Card {
        self.node(WidgetNode::Heading { text: text.into() })
    }

    /// A paragraph; may hold line breaks.
    pub fn text(self, text: impl Into<String>) -> Card {
        self.node(WidgetNode::text(text))
    }

    /// Lines with a bullet each. None at all adds nothing.
    pub fn list<T: Into<String>>(self, items: impl IntoIterator<Item = T>) -> Card {
        let items: Vec<WidgetNode> = items.into_iter().map(WidgetNode::text).collect();
        match items.is_empty() {
            true => self,
            false => self.node(WidgetNode::List { items }),
        }
    }

    /// A name and its value. Rows added one after another line up as one table.
    pub fn row(mut self, key: impl Into<String>, value: impl Into<String>) -> Card {
        let row = KeyValueRow {
            key: key.into(),
            value: value.into(),
        };
        if let Some(WidgetNode::KeyValue { rows }) = self.content.last_mut() {
            rows.push(row);
            return self;
        }
        self.node(WidgetNode::KeyValue { rows: vec![row] })
    }

    /// How far along something is: `value` of `max`, no further.
    pub fn progress(self, label: impl Into<String>, value: u32, max: u32) -> Card {
        self.node(WidgetNode::Progress {
            label: Some(label.into()),
            value,
            max,
        })
    }

    /// A moment, which each reader sees in their own zone, with how far off it is.
    pub fn time(self, label: impl Into<String>, at: OffsetDateTime) -> Card {
        self.node(WidgetNode::Time {
            label: Some(label.into()),
            at,
        })
    }

    /// People, as pictures and names, without notifying them. Nobody at all adds
    /// nothing. Readers see those who can read the channel; the rest are only counted.
    pub fn people(self, label: impl Into<String>, ids: impl IntoIterator<Item = UserId>) -> Card {
        let ids: Vec<UserId> = ids.into_iter().collect();
        match ids.is_empty() {
            true => self,
            false => self.node(WidgetNode::People {
                label: Some(label.into()),
                ids,
            }),
        }
    }

    /// A way into a channel of the workspace, for readers who can see it.
    pub fn channel(self, id: ChannelId) -> Card {
        self.node(WidgetNode::Channel { id })
    }

    /// Numbers over time, one chart a message.
    pub fn chart(self, chart: Chart) -> Card {
        self.node(WidgetNode::Chart(chart.0))
    }

    /// Things one under another, in columns: up to 30 in a card. A long list folds, and whoever
    /// wants the rest opens it in place. A row here has no button and runs no clock: buttons go
    /// beside the card. None at all adds nothing.
    pub fn rows(self, rows: impl IntoIterator<Item = Row>) -> Card {
        let rows: Vec<_> = rows.into_iter().map(Row::into_row).collect();
        match rows.is_empty() {
            true => self,
            false => self.node(WidgetNode::Rows { rows }),
        }
    }

    /// How tests went: a row with a tick or a cross and the numbers, then one for each that
    /// failed.
    pub fn tests(self, run: TestRun) -> Card {
        let key = self.key();
        self.rows(run.rows(&key))
    }

    /// Things side by side, each with its number and a bar: versions, answers in a vote, disks.
    /// For numbers over time take a [`chart`](Self::chart).
    pub fn compared<P: Into<Point>>(
        self,
        unit: &str,
        things: impl IntoIterator<Item = (impl Into<String>, P)>,
    ) -> Card {
        let key = self.key();
        self.rows(results::compared(&key, unit, things))
    }

    /// For the ids of rows made here: another for each part.
    fn key(&self) -> String {
        format!("part-{}", self.content.len())
    }

    /// A line between parts.
    pub fn divider(self) -> Card {
        self.node(WidgetNode::Divider)
    }

    /// Any other node.
    pub fn node(mut self, node: WidgetNode) -> Card {
        self.content.push(node);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    /// The nodes, as the bot API takes them (a widget's content too).
    pub fn into_nodes(self) -> Vec<WidgetNode> {
        self.content
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_in_a_row_are_one_table() {
        let nodes = Card::new()
            .row("Map", "Ascent")
            .row("Mode", "Ranked")
            .divider()
            .row("Asked by", "Ada")
            .into_nodes();
        assert_eq!(nodes.len(), 3);
        assert!(matches!(&nodes[0], WidgetNode::KeyValue { rows } if rows.len() == 2));
        assert!(matches!(&nodes[2], WidgetNode::KeyValue { rows } if rows.len() == 1));
    }

    #[test]
    fn an_empty_group_or_list_is_left_out() {
        let card = Card::new().people("Maybe", []).list(Vec::<String>::new());
        assert!(card.is_empty(), "the server refuses an empty one");
        let card = card.people("In", [UserId::new()]);
        assert!(!card.is_empty());
    }
}
