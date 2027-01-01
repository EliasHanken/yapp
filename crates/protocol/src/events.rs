//! Events for bots (M3, ADR-0016 section 4): what happened in a workspace, sent to the
//! installations that may know, by signed webhook or the bot gateway, in one envelope.
//! The `data` types are their own, not the client's, so a change made for the app can't
//! change a bot's contract; adding an optional field keeps the version.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AppId, ChannelId, DeliveryId, InstallationId, MessageId, WorkspaceId};

use crate::asks::{AskAnsweredData, AskOverData};
use crate::bot::{BotAuthorDto, BotMemberDto, BotMessageDto};
use crate::interactions::InteractionData;
use crate::panels::PanelEventData;

/// The version of every event's `data` in M3.
pub const EVENT_VERSION: u32 = 1;

/// One event for one installation. `delivery_id` is the same on every retry: bots
/// deduplicate by it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub delivery_id: DeliveryId,
    /// `type` and `data`; a `type` this build doesn't know is [`Event::Unknown`].
    #[serde(flatten, deserialize_with = "event_or_unknown")]
    pub event: Event,
    pub version: u32,
    pub app_id: AppId,
    pub installation_id: InstallationId,
    pub workspace_id: WorkspaceId,
    /// When the change committed (UTC).
    #[serde(with = "time::serde::rfc3339")]
    pub occurred_at: OffsetDateTime,
}

/// What happened: the envelope's `type`, and its `data`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum Event {
    #[serde(rename = "message.created")]
    MessageCreated(MessageEventData),
    #[serde(rename = "message.updated")]
    MessageUpdated(MessageEventData),
    #[serde(rename = "message.deleted")]
    MessageDeleted(MessageDeletedData),
    #[serde(rename = "reaction.added")]
    ReactionAdded(ReactionAddedData),
    #[serde(rename = "workspace.member.joined")]
    WorkspaceMemberJoined(MemberJoinedData),
    #[serde(rename = "app.installed")]
    AppInstalled(AppInstalledData),
    #[serde(rename = "app.uninstalled")]
    AppUninstalled(AppUninstalledData),
    /// A test its developer or the workspace's admins sent (`apps.dev.v1`): it says
    /// nothing happened, and needs no answer beyond the usual `2xx` or ack.
    #[serde(rename = "app.ping")]
    AppPing(AppPingData),
    /// Someone used one of its commands or clicked one of its buttons (M3 slice 5).
    #[serde(rename = "interaction")]
    Interaction(InteractionData),
    /// Someone put its panel in a channel (`panels.v1`). Sent without a subscription to
    /// every app with panels, like the next.
    #[serde(rename = "panel.added")]
    PanelAdded(PanelEventData),
    /// Someone took its panel out of a channel (`panels.v1`).
    #[serde(rename = "panel.removed")]
    PanelRemoved(PanelEventData),
    /// Somebody answered its ask (`asks.v1`). Sent without a subscription to every app with the
    /// `asks` scope, like the next. Only a hint: a yes has to be taken.
    #[serde(rename = "ask.answered")]
    AskAnswered(AskAnsweredData),
    /// Its ask ended without an answer, or its yes is void (`asks.v1`).
    #[serde(rename = "ask.over")]
    AskOver(AskOverData),
    /// An event a newer server sends: acknowledged and skipped. Never sent.
    /// (`#[serde(other)]` can't skip an adjacently tagged variant's `data`, so
    /// [`EventEnvelope`] decodes it by [`Event::KNOWN`].)
    #[serde(skip)]
    Unknown,
}

impl Event {
    /// Every `type` this build knows.
    pub const KNOWN: &[&str] = &[
        "message.created",
        "message.updated",
        "message.deleted",
        "reaction.added",
        "workspace.member.joined",
        "app.installed",
        "app.uninstalled",
        "interaction",
        "app.ping",
        "panel.added",
        "panel.removed",
        "ask.answered",
        "ask.over",
    ];

    /// Its `type`, as manifests name it.
    pub fn type_name(&self) -> &'static str {
        match self {
            Event::MessageCreated(_) => "message.created",
            Event::MessageUpdated(_) => "message.updated",
            Event::MessageDeleted(_) => "message.deleted",
            Event::ReactionAdded(_) => "reaction.added",
            Event::WorkspaceMemberJoined(_) => "workspace.member.joined",
            Event::AppInstalled(_) => "app.installed",
            Event::AppUninstalled(_) => "app.uninstalled",
            Event::AppPing(_) => "app.ping",
            Event::Interaction(_) => "interaction",
            Event::PanelAdded(_) => "panel.added",
            Event::PanelRemoved(_) => "panel.removed",
            Event::AskAnswered(_) => "ask.answered",
            Event::AskOver(_) => "ask.over",
            Event::Unknown => "unknown",
        }
    }
}

/// Decode an envelope's event, reading a `type` this build doesn't know as
/// [`Event::Unknown`] (the compatibility rule, ADR-0007), whatever its `data`.
fn event_or_unknown<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Event, D::Error> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        data: serde_json::Value,
    }
    let raw = Raw::deserialize(d)?;
    if !Event::KNOWN.contains(&raw.kind.as_str()) {
        return Ok(Event::Unknown);
    }
    let tagged = serde_json::json!({ "type": raw.kind, "data": raw.data });
    serde_json::from_value(tagged).map_err(serde::de::Error::custom)
}

/// `message.created` and `message.updated`: the message as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageEventData {
    pub channel_id: ChannelId,
    pub message: BotMessageDto,
}

/// `message.deleted`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDeletedData {
    pub channel_id: ChannelId,
    pub message_id: MessageId,
}

/// `reaction.added`: who added which emoji (a standard emoji, or `:name:` for a
/// workspace's own).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionAddedData {
    pub channel_id: ChannelId,
    pub message_id: MessageId,
    pub user: BotAuthorDto,
    pub emoji: String,
}

/// `workspace.member.joined`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberJoinedData {
    pub member: BotMemberDto,
}

/// `app.installed`: the version and scopes the workspace approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInstalledData {
    pub version: String,
    pub scopes: Vec<String>,
}

/// `app.uninstalled`: the installation is gone, its token too. Sent by webhook only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUninstalledData {}

/// `app.ping`: nothing, on purpose. No author, no channel, no text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPingData {}
