//! Slash commands, buttons and a select (M3 slice 5, ADR-0016 section 7): a person uses
//! an app's command or clicks one of its bot's buttons, the server sends the bot an
//! `interaction` event, and the bot answers it once, within seconds, in the channel or
//! only to that person.
//!
//! Components travel to people inside messages and to bots inside their own messages,
//! so their types are shared. Newer servers may add component kinds and fields: a
//! client shows what it knows and skips the rest (`Unknown`).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::OffsetDateTime;
use yapp_domain::command_option::OptionKind;
use yapp_domain::{ChannelId, InstallationId, InteractionId, MessageId};

use crate::bot::{BotMemberDto, BotMessageDto};
use crate::http::{MessageDto, UserDto};
use crate::widgets::WidgetNode;

/// A button, a select, a note or a card on a bot's message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", remote = "Self")]
pub enum ComponentDto {
    Button(ButtonDto),
    Select(SelectDto),
    /// A quiet line between the text and the buttons (M3 slice 11): what changed, say,
    /// when a bot updates its message in place.
    Note(NoteDto),
    /// A card under the text (`message_cards.v1`). The text always shows above it, so
    /// an app that doesn't know cards still shows the message and its buttons.
    Card(CardDto),
    /// A kind a newer server knows, as it came: not shown. A bot may never send it.
    #[serde(skip)]
    Unknown(serde_json::Value),
}

impl ComponentDto {
    /// Every kind above, as `type` names it.
    const KINDS: &[&str] = &["button", "select", "note", "card"];
}

impl<'de> Deserialize<'de> for ComponentDto {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        crate::kinds::read(from, Self::KINDS, Self::deserialize, Self::Unknown)
    }
}

impl Serialize for ComponentDto {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unknown(as_it_came) => as_it_came.serialize(to),
            known => Self::serialize(known, to),
        }
    }
}

/// A note: a short muted line, at most one a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteDto {
    /// 1 to 100 characters, one line, nothing hidden.
    pub text: String,
}

/// A card: the nodes a widget has, in a message, at most one a message. Buttons go beside
/// it, as the message's own components, never in it: an app that skips the card must
/// still show them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardDto {
    pub content: Vec<WidgetNode>,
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
    pub(crate) fn is_secondary(&self) -> bool {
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
    /// What to type after the name, such as `<question>` (said from its options when
    /// the manifest doesn't say).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<String>,
    /// What it takes, in order, the required ones first (M3 slice 11). Empty: it takes
    /// a line of text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<CommandOptionDto>,
    /// The app's bot, which answers it.
    pub bot: UserDto,
}

/// One option of a command (M3 slice 11): its value is checked by the server before the
/// bot sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOptionDto {
    pub name: String,
    pub kind: OptionKindDto,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// A few words shown with it ("such as 2d6").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// For a choice: what may be chosen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

/// What an option takes ([`yapp_domain::command_option::OptionKind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKindDto {
    Text,
    Number,
    Person,
    Channel,
    Choice,
    Time,
    /// A kind a newer server knows: filled in as text.
    #[serde(other)]
    Unknown,
}

impl From<OptionKind> for OptionKindDto {
    fn from(kind: OptionKind) -> Self {
        match kind {
            OptionKind::Text => Self::Text,
            OptionKind::Number => Self::Number,
            OptionKind::Person => Self::Person,
            OptionKind::Channel => Self::Channel,
            OptionKind::Choice => Self::Choice,
            OptionKind::Time => Self::Time,
        }
    }
}

/// An option's value as the person gave it, in [`InteractRequest::Command`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionInputDto {
    pub name: String,
    /// As typed or picked: `@bob`, `#general`, `tomorrow 9:00`, an RFC 3339 instant.
    pub value: String,
}

/// An option's value as the bot gets it: checked and resolved by the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionValueDto {
    pub name: String,
    #[serde(flatten)]
    pub value: OptionValue,
}

/// A checked value, by kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OptionValue {
    Text {
        text: String,
    },
    /// Finite; whole numbers stay whole.
    Number {
        number: serde_json::Number,
    },
    /// A member of the workspace.
    Person {
        user: BotMemberDto,
    },
    /// A channel of the workspace the person can see.
    Channel {
        channel: ChannelRefDto,
    },
    /// One of the declared choices, as the manifest writes it.
    Choice {
        choice: String,
    },
    /// A time ahead, within a year.
    Time {
        #[serde(with = "time::serde::rfc3339")]
        at: OffsetDateTime,
    },
    /// A kind a newer server checks: its value is left out. Never sent.
    #[serde(other)]
    Unknown,
}

/// A channel named in an option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRefDto {
    pub id: ChannelId,
    pub name: String,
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
        /// Its options' values (M3 slice 11). Empty for a command with options: the
        /// server reads them from `text`, a word each (a time, and text before one, may be
        /// several).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<OptionInputDto>,
        /// The person's offset from UTC in minutes, for times such as "tomorrow 9:00".
        #[serde(default, skip_serializing_if = "is_zero")]
        utc_offset_minutes: i16,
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
    /// Press button `custom_id` in an app's widget in this channel (M3 slice 6), or on its
    /// panel there ([`crate::panels`]), whose id is then `widget_id`.
    WidgetButton {
        installation_id: InstallationId,
        widget_id: String,
        custom_id: String,
        /// The row it's on, if it's a row's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<String>,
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
    /// Used `/name text`; with options, their checked values (M3 slice 11).
    Command {
        name: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<OptionValueDto>,
    },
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
    /// Pressed button `custom_id` in widget or panel `widget_id` in the channel (M3 slice 6).
    WidgetButton {
        widget_id: String,
        custom_id: String,
        /// The row it's on, if it's a row's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<String>,
        /// They may look at it, but not use commands in the channel. An answer
        /// for the channel is refused (`private_only`), one for them alone isn't.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_only: bool,
    },
    /// Something a newer server lets people do: answered by no handler. Never sent.
    #[serde(other)]
    Unknown,
}

/// `POST /v1/bot/interactions/{id}/answer` (`commands`): answer once. With a `body`, a
/// message: in the channel (it may carry components), or with `ephemeral` only to the
/// person, never stored and never sent to anyone else (text only). Without one, the
/// click is just acknowledged (say, after editing the message it was on). `later` alone
/// asks for more time first (`answer.later.v1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotAnswerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentDto>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ephemeral: bool,
    /// Take the person who pressed to this message, if they're still on the panel they
    /// pressed on (`panels.v1`). Only with a message in the channel.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub take_there: bool,
    /// This isn't the answer yet: it takes longer, up to [`LATER_SECONDS`] from the use
    /// (`answer.later.v1`). Nothing else may be said with it. Once: said again, it changes
    /// nothing. A bot reached by webhook answers that with `200` first, and works on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub later: bool,
}

/// How long a bot that said `later` has, from when someone used it.
pub const LATER_SECONDS: u32 = 120;

impl BotAnswerRequest {
    /// Whether it only acknowledges: no message, to anyone.
    pub fn is_bare(&self) -> bool {
        *self == BotAnswerRequest::default()
    }
}

/// The answer to [`BotAnswerRequest`]: the message posted in the channel, if it was.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAnswerResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<BotMessageDto>,
    /// To `later`: the answer must be in by then.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_at: Option<OffsetDateTime>,
}

/// What the `message.ephemeral` gateway frame carries: a bot's answer only you see.
/// It has no seq and isn't stored: it's gone when the app restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EphemeralMessage {
    pub interaction_id: InteractionId,
    pub message: MessageDto,
}

/// `GET /v1/channels/{id}/interactions/{interaction_id}` (`answer.kept.v1`): what became of
/// your own use of an app there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum InteractionOutcome {
    /// The bot hasn't answered yet, and has `seconds` left.
    Waiting {
        seconds: u32,
        /// It said that it's at work on it ([`BotAnswerRequest::later`]).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        at_work: bool,
    },
    /// It answered.
    Answered {
        /// What it said only to you, while the server still holds it. Without it: it
        /// answered in the channel, or without a word, or the words are gone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<Box<MessageDto>>,
    },
    /// Its time ran out without an answer.
    NotAnswered,
    /// The server has nothing to tell: no such use there, or somebody else's, or you can't read
    /// the channel (any more), or it was too long ago. Also what a newer server may say that
    /// this build doesn't know.
    #[serde(other)]
    Unknown,
}

fn is_zero(n: &i16) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_option_value_says_its_kind_beside_its_name() {
        let v = OptionValueDto {
            name: "n".into(),
            value: OptionValue::Number {
                number: serde_json::Number::from(3),
            },
        };
        let json = serde_json::to_string(&v).expect("serializes");
        assert_eq!(json, r#"{"name":"n","kind":"number","number":3}"#);
        assert_eq!(serde_json::from_str::<OptionValueDto>(&json).ok(), Some(v));
    }

    #[test]
    fn an_option_kind_from_a_newer_server_is_unknown() {
        let o: CommandOptionDto =
            serde_json::from_str(r#"{"name":"c","kind":"colour"}"#).expect("reads");
        assert_eq!(o.kind, OptionKindDto::Unknown);
    }

    #[test]
    fn an_old_command_request_still_reads() {
        let r: InteractRequest = serde_json::from_str(
            r#"{"type":"command","installation_id":"0190a6f0-0000-7000-8000-000000000000","name":"roll","text":"2d6"}"#,
        )
        .expect("reads");
        assert!(
            matches!(r, InteractRequest::Command { options, utc_offset_minutes: 0, .. } if options.is_empty())
        );
    }
}
