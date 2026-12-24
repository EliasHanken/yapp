//! Widgets (M3 slice 6, ADR-0016 section 8): a bot sets what its widget shows in a
//! channel as a tree of host components, and the app draws it in the channel's Details
//! panel, in its own style. Plain values only: no markup, no scripts, no addresses the
//! app would fetch. A widget's buttons send the bot an interaction (section 7). A card in
//! a message holds the same nodes ([`crate::interactions::CardDto`]).
//!
//! `people` and `channel` carry ids alone: the server never puts a name beside them, and
//! an app names only who and what its own reader may see (`message_cards.v1`).
//!
//! Newer servers may add node kinds and fields: a client shows what it knows and skips
//! the rest (`Unknown`).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, InstallationId, UserId};

use crate::http::UserDto;
use crate::interactions::ButtonStyle;
use crate::panels::PanelRow;

/// One thing a widget shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", remote = "Self")]
pub enum WidgetNode {
    /// A short title for what follows.
    Heading { text: String },
    /// A paragraph; may hold line breaks.
    Text { text: String },
    /// Items one under another; an item may itself be a list (nesting is limited).
    List { items: Vec<WidgetNode> },
    /// Rows of a name and its value ("Votes: 12").
    KeyValue { rows: Vec<KeyValueRow> },
    /// How far along something is: `value` of `max`.
    Progress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        value: u32,
        max: u32,
    },
    /// A button: pressing it sends the bot `custom_id`.
    Button {
        custom_id: String,
        label: String,
        #[serde(default, skip_serializing_if = "ButtonStyle::is_secondary")]
        style: ButtonStyle,
    },
    /// A line between parts.
    Divider,
    /// A moment, shown in the reader's own zone, and how far off it is.
    Time {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(with = "time::serde::rfc3339")]
        at: OffsetDateTime,
    },
    /// People, shown as pictures and names in this order. Nobody is notified. Each
    /// reader sees those who can read the channel; the rest are only counted.
    People {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        ids: Vec<UserId>,
    },
    /// A way into a channel of the same workspace, for readers who can see it. Others
    /// learn neither its name nor whether it's still there.
    Channel { id: ChannelId },
    /// People, things or tasks one under another, in columns the app lines up. Only on
    /// panels ([`crate::panels`]): an app from before them would leave a hole in a card.
    Rows { rows: Vec<PanelRow> },
    /// A kind a newer server knows, as it came: not shown. A bot may never send it.
    #[serde(skip)]
    Unknown(serde_json::Value),
}

impl WidgetNode {
    /// Every kind above, as `type` names it.
    pub const KINDS: &[&str] = &[
        "heading",
        "text",
        "list",
        "key_value",
        "progress",
        "button",
        "divider",
        "time",
        "people",
        "channel",
        "rows",
    ];
}

impl<'de> Deserialize<'de> for WidgetNode {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        crate::kinds::read(from, Self::KINDS, Self::deserialize, Self::Unknown)
    }
}

impl Serialize for WidgetNode {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unknown(as_it_came) => as_it_came.serialize(to),
            known => Self::serialize(known, to),
        }
    }
}

/// A row of a key–value node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValueRow {
    pub key: String,
    pub value: String,
}

/// `PUT /v1/bot/channels/{id}/widgets/{widget_id}`: what the widget shows now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetWidgetRequest {
    pub content: Vec<WidgetNode>,
}

/// A widget as people's apps get it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetDto {
    pub installation_id: InstallationId,
    /// The app's own name for it, from its manifest.
    pub widget_id: String,
    /// Its title, from the approved manifest.
    pub title: String,
    /// The bot that sets it.
    pub bot: UserDto,
    pub content: Vec<WidgetNode>,
    /// Goes up by one each time it's set.
    pub rev: u64,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// `PUT /v1/bot/channels/{id}/widgets/{widget_id}`'s answer, and the response of
/// `GET /v1/channels/{id}/widgets` holds a list of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetsResponse {
    pub widgets: Vec<WidgetDto>,
}
