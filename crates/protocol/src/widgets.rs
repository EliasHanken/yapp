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
//! the rest (`Unknown`). A known field never changes its type, and a needed one stays
//! needed; should a server break that, an app loses the block, not the page (`as_shown`).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, InstallationId, UserId};

use crate::chart::Chart;
use crate::http::UserDto;
use crate::interactions::ButtonStyle;
use crate::lines::Sheet;
use crate::panels::PanelRow;

/// One thing a widget shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", remote = "Self")]
pub enum WidgetNode {
    /// A short title for what follows.
    Heading { text: String },
    /// A paragraph; may hold line breaks.
    Text {
        text: String,
        /// A remark beside what matters: the app draws it small and grey. Only on a
        /// panel's page (`panels.v2`), and refused elsewhere. An app from before it draws it
        /// like the rest.
        #[serde(default, skip_serializing_if = "is_false")]
        small: bool,
        /// It says in words what the chart or the rows after it show, for an app from before
        /// `message_cards.v2`. One that draws those leaves this out. Only the server writes it.
        #[serde(default, skip_serializing_if = "is_false")]
        stands_in: bool,
    },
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
    /// panels ([`crate::panels`]) and, without buttons, in cards (`message_cards.v2`).
    Rows { rows: Vec<PanelRow> },
    /// Text in letters of one width, on sheets that each reader turns for themselves. Only
    /// on panels.
    Lines { sheets: Vec<Sheet> },
    /// Numbers over time, drawn by the app. Only on panels and in cards, like `Rows`.
    Chart(Chart),
    /// A kind a newer server knows, or one an app can't read (`as_shown`), as it came: not
    /// shown. A bot may never send it.
    #[serde(skip)]
    Unknown(Value),
}

fn is_false(it: &bool) -> bool {
    !it
}

impl WidgetNode {
    /// A paragraph like any other.
    pub fn text(text: impl Into<String>) -> WidgetNode {
        WidgetNode::Text {
            text: text.into(),
            small: false,
            stands_in: false,
        }
    }

    /// Whether it's only there for an app that can't draw what comes after it.
    pub fn stands_in(&self) -> bool {
        matches!(
            self,
            WidgetNode::Text {
                stands_in: true,
                ..
            }
        )
    }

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
        "lines",
        "chart",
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

/// Read what a server gives an app to show, for as much of it as this app can read: the rest
/// stays as it came, in [`WidgetNode::Unknown`]. What's sent to a server is read strictly.
pub(crate) fn as_shown<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<WidgetNode>, D::Error> {
    Ok(all_shown(Vec::deserialize(from)?))
}

fn all_shown(blocks: Vec<Value>) -> Vec<WidgetNode> {
    blocks.into_iter().flat_map(shown).collect()
}

/// `block`, in several where only some of its rows can be read.
fn shown(block: Value) -> Vec<WidgetNode> {
    if let Ok(node) = serde_json::from_value(block.clone()) {
        return vec![node];
    }
    let kind = block.get("type").and_then(Value::as_str);
    match (kind, block.get("items"), block.get("rows")) {
        (Some("list"), Some(Value::Array(items)), _) => vec![WidgetNode::List {
            items: all_shown(items.clone()),
        }],
        (Some("rows"), _, Some(Value::Array(rows))) => rows_shown(rows.clone()),
        _ => vec![WidgetNode::Unknown(block)],
    }
}

/// `rows` in their order, those that can't be read in blocks of their own.
fn rows_shown(rows: Vec<Value>) -> Vec<WidgetNode> {
    let mut blocks = Vec::new();
    for row in rows {
        match (serde_json::from_value(row.clone()), blocks.last_mut()) {
            (Ok(row), Some(WidgetNode::Rows { rows })) => rows.push(row),
            (Ok(row), _) => blocks.push(WidgetNode::Rows { rows: vec![row] }),
            (Err(_), Some(WidgetNode::Unknown(block))) => {
                if let Some(rows) = block["rows"].as_array_mut() {
                    rows.push(row);
                }
            }
            (Err(_), _) => {
                blocks.push(WidgetNode::Unknown(
                    json!({ "type": "rows", "rows": [row] }),
                ));
            }
        }
    }
    blocks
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
    #[serde(deserialize_with = "as_shown")]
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
