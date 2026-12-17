//! Events for bots (M3, ADR-0016 section 4): what happened in a workspace, sent to the
//! installations that may know, by signed webhook or the bot gateway, in one envelope.
//! The `data` types are their own, not the client's, so a change made for the app can't
//! change a bot's contract; adding an optional field keeps the version.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AppId, ChannelId, DeliveryId, InstallationId, MessageId, WorkspaceId};

use crate::bot::{BotAuthorDto, BotMemberDto, BotMessageDto};
use crate::interactions::InteractionData;

/// The version of every event's `data` in M3.
pub const EVENT_VERSION: u32 = 1;

/// One event for one installation. `delivery_id` is the same on every retry: bots
/// deduplicate by it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub delivery_id: DeliveryId,
    /// `type` and `data`.
    #[serde(flatten)]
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
    /// Someone used one of its commands or clicked one of its buttons (M3 slice 5).
    #[serde(rename = "interaction")]
    Interaction(InteractionData),
}

impl Event {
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
            Event::Interaction(_) => "interaction",
        }
    }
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
