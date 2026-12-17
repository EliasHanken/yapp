//! Slash commands, buttons and a select (M3 slice 5, ADR-0016 section 7): a person uses
//! an app's command or clicks one of its bot's buttons, the server sends the bot an
//! `interaction` event, and the bot answers it once, within seconds, in the channel or
//! only to that person.
//!
//! Components travel to people inside messages and to bots inside their own messages,
//! so their types are shared. Newer servers may add component kinds and fields: a
//! client shows what it knows and skips the rest (`Unknown`).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, InstallationId, InteractionId, MessageId};

use crate::bot::{BotMemberDto, BotMessageDto};
use crate::http::{MessageDto, UserDto};

/// A button or a select on a bot's message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ComponentDto {
    Button(ButtonDto),
    Select(SelectDto),
    /// A kind a newer server knows: not shown. A bot may never send it.
    #[serde(other)]
    Unknown,
}

/// A button: clicking it sends the bot `custom_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonDto {
    /// The bot's own name for it, sent back on a click: 1 to 100 visible ASCII
    /// characters, unique among the message's components.
    pub custom_id: String,
    /// What it says: 1 to 40 characters, one line, nothing hidden.
    pub label: String,
    #[serde(default, skip_serializing_if = "ButtonStyle::is_secondary")]
    pub style: ButtonStyle,
}

/// How a button looks: the app chooses a meaning, the host chooses the colours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonStyle {
    /// The main thing to do.
    Primary,
    #[default]
    Secondary,
    /// Something that destroys or can't be undone.
    Danger,
    /// A style a newer server knows: shown as secondary. A bot may never send it.
    #[serde(other)]
    Unknown,
}

impl ButtonStyle {
    fn is_secondary(&self) -> bool {
        *self == ButtonStyle::Secondary
    }
}

/// A select: choosing an option sends the bot `custom_id` and the option's `value`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectDto {
    /// As a button's.
    pub custom_id: String,
    /// Shown before anything is chosen: up to 40 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// 1 to 25, their values unique.
    pub options: Vec<SelectOptionDto>,
}

/// One choice in a select.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectOptionDto {
    /// Sent to the bot: as a `custom_id`.
    pub value: String,
    /// What it says: as a button's label.
    pub label: String,
}

/// A slash command someone may use in a channel: `GET /v1/channels/{id}/commands`
/// lists those of apps installed in its workspace whose bot can read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandDto {
    pub installation_id: InstallationId,
    /// What follows the `/`.
    pub name: String,
    pub description: String,
    /// What to type after the name, such as `<question>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<String>,
    /// The app's bot, which answers it.
    pub bot: UserDto,
}

/// `GET /v1/channels/{id}/commands`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandsResponse {
    pub commands: Vec<CommandDto>,
}

/// `POST /v1/channels/{id}/interactions`: use a command, or click a button or choose in
/// a select on a bot's message in that channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum InteractRequest {
    Command {
        installation_id: InstallationId,
        name: String,
        /// What was typed after the command, trimmed; may be empty.
        #[serde(default)]
        text: String,
    },
    Button {
        message_id: MessageId,
        custom_id: String,
    },
    Select {
        message_id: MessageId,
        custom_id: String,
        value: String,
    },
    /// Press button `custom_id` in an app's widget in this channel (M3 slice 6).
    WidgetButton {
        installation_id: InstallationId,
        widget_id: String,
        custom_id: String,
    },
}

/// The answer to [`InteractRequest`] (`202 Accepted`): the bot has until `expires_at`
/// to answer. `interaction.answered` names it once it has; if that hasn't come by then,
/// the bot didn't answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractResponse {
    pub interaction_id: InteractionId,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

/// The `interaction` event's data: who did what, where. Answer it with
/// `POST /v1/bot/interactions/{interaction_id}/answer` before `expires_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractionData {
    pub interaction_id: InteractionId,
    pub channel_id: ChannelId,
    /// Who did it.
    pub user: BotMemberDto,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// `kind` and what goes with it.
    #[serde(flatten)]
    pub action: InteractionAction,
}

/// What the person did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InteractionAction {
    /// Used `/name text`.
    Command { name: String, text: String },
    /// Clicked button `custom_id` on the bot's message.
    Button {
        message_id: MessageId,
        custom_id: String,
    },
    /// Chose `value` in select `custom_id` on the bot's message.
    Select {
        message_id: MessageId,
        custom_id: String,
        value: String,
    },
    /// Pressed button `custom_id` in widget `widget_id` in the channel (M3 slice 6).
    WidgetButton {
        widget_id: String,
        custom_id: String,
    },
}

/// `POST /v1/bot/interactions/{id}/answer` (`commands`): answer once. With a `body`, a
/// message: in the channel (it may carry components), or with `ephemeral` only to the
/// person, never stored and never sent to anyone else (text only). Without one, the
/// click is just acknowledged (say, after editing the message it was on).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotAnswerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentDto>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ephemeral: bool,
}

/// The answer to [`BotAnswerRequest`]: the message posted in the channel, if it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAnswerResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<BotMessageDto>,
}

/// What the `message.ephemeral` gateway frame carries: a bot's answer only you see.
/// It has no seq and isn't stored: it's gone when the app restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EphemeralMessage {
    pub interaction_id: InteractionId,
    pub message: MessageDto,
}
