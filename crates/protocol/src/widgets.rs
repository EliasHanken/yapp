//! Widgets (M3 slice 6, ADR-0016 section 8): a bot sets what its widget shows in a
//! channel as a tree of host components, and the app draws it in the channel's Details
//! panel, in its own style. Plain values only: no markup, no scripts, no addresses the
//! app would fetch. A widget's buttons send the bot an interaction (section 7).
//!
//! Newer servers may add node kinds and fields: a client shows what it knows and skips
//! the rest (`Unknown`).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::InstallationId;

use crate::http::UserDto;
use crate::interactions::ButtonStyle;

/// One thing a widget shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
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
        #[serde(default, skip_serializing_if = "is_secondary")]
        style: ButtonStyle,
    },
    /// A line between parts.
    Divider,
    /// A kind a newer server knows: not shown. A bot may never send it.
    #[serde(other)]
    Unknown,
}

fn is_secondary(style: &ButtonStyle) -> bool {
    *style == ButtonStyle::Secondary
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
