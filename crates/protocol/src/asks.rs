//! A bot asks, a person says yes (`asks.v1`, ADR-0016's amendment of 2026-12-28,
//! docs/plans/2026-12-26-needs-your-yes.md): the bot shows one exact thing it wants to do, as a
//! card on a message, and somebody who may answers Yes or No. A yes counts once, for exactly
//! what was shown, and not after its time.
//!
//! What a yes is for is the [`AskFingerprint`] of the card. The server, the app and the bot kit
//! each make it with [`AskCardDto::fingerprint`] from the card they hold, and nobody takes it
//! from another: the server doesn't put it in the message, and the app sends the one of the card
//! it drew.
//!
//! For the bot (`asks`, and `messages:write` to ask):
//!
//! - `POST /v1/bot/channels/{id}/asks` ([`NewAsk`]): ask. Answers [`AskMade`].
//! - `POST /v1/bot/asks/{id}/take` ([`TakeAsk`]): fetch the yes, once. Answers [`TakenAsk`].
//! - `POST /v1/bot/asks/{id}/result` ([`AskResult`]): how it went, once, after taking it.
//! - `DELETE /v1/bot/asks/{id}` ([`TakeBackAsk`]): take it back, while nobody has answered.
//!
//! For a person: `POST /v1/asks/{id}/answer` ([`AnswerAsk`]). Answers [`AskDto`], which is also on
//! the message ([`crate::http::MessageDto::ask`]) and goes with it as `message.updated` whenever it
//! changes.
//!
//! The bot is told by `ask.answered` and `ask.over`, without a subscription. They're hints, which may
//! come late, twice or never: only [`TakenAsk`] lets it do the thing.
//!
//! Not to be mixed up with [`crate::ask`]: there a person asks a bot, aloud.
//!
//! None of these types writes a card's text out for a log.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use time::OffsetDateTime;
use yapp_domain::{
    AskId, AskRunId, ChannelId, ClientAskId, InteractionId, Known, MessageId, UserId,
};

use crate::http::UserDto;

mod fingerprint;

pub use fingerprint::{
    ASK_FORMAT, AskCardError, AskFingerprint, MAX_ASK_ACTION_CHARS, MAX_ASK_ACTION_TITLE_CHARS,
    MAX_ASK_HOW_CHARS, MAX_ASK_SAYS_CHARS, MAX_ASK_TEXT_CHARS, MAX_ASK_TITLE_CHARS,
    MAX_ASK_TO_CHARS, MAX_ASK_WHY_CHARS, MAX_ASK_YES_CHARS, NotAFingerprint, check_line,
};

/// The text of a message that asks, for whatever can't show the card: older apps, notifications,
/// search, other bots and AI tools. It never has a word of the bot's.
pub const ASK_BODY: &str = "Asks for a yes. Update YAPP to see it and answer.";

/// Everything a yes is for, as the server froze it. It never changes: a bot that wants other
/// words takes the ask back and asks anew.
///
/// Whatever a card comes to show that decides what a yes means gets a field here, one in the
/// fingerprint and a new [`ASK_FORMAT`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskCardDto {
    /// [`ASK_FORMAT`].
    pub format: u32,
    pub ask_id: AskId,
    pub channel_id: ChannelId,
    /// Which bot asks: its account.
    pub bot: UserId,
    /// What it was called when it asked.
    pub bot_name: String,
    pub does: AskDoer,
    /// Which of its app's actions it asks for: the id in the manifest, by which the bot picks what
    /// it does. The server fills in this and the next, never the bot.
    pub action: String,
    /// What the action is called, as an admin approved it. Say it in YAPP's own words, apart from
    /// the bot's: a bot may ask for one action and write about another.
    pub action_title: String,
    /// What it's about, such as "Send this order?".
    pub title: String,
    /// Where the thing goes, such as "the pottery".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub exactly: Exactly,
    /// What the button says after "Yes, ". The word Yes is ours. None: it says "Yes".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes: Option<String>,
    pub undo: Undo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// An answer counts until then. In whole seconds.
    #[serde(with = "time::serde::rfc3339")]
    pub until: OffsetDateTime,
    pub answered_by: AskAnswerers,
    /// How many of them have to say yes: 1.
    pub yeses: u32,
    /// Who used the bot before it asked, if the bot says so and the server saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<AskAfter>,
}

impl AskCardDto {
    /// Every word of the bot's on it, one under the other: what a report keeps.
    pub fn words(&self) -> String {
        let Exactly::Text { text } = &self.exactly;
        let lines = [&self.to, &self.yes, &self.undo.how, &self.why];
        let lines = lines.into_iter().flatten().map(String::as_str);
        let words: Vec<&str> = [self.title.as_str(), text]
            .into_iter()
            .chain(lines)
            .collect();
        words.join("\n")
    }
}

/// Who does the thing once there's a yes. With one value for now: a machine that signs, or the
/// server itself, would be others, each in a format of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskDoer {
    /// The bot. YAPP can't check that it does.
    Bot,
}

/// The exact thing a yes is for.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Exactly {
    /// Plain text, shown letter for letter: no formatting, names or links in it. The one place on
    /// a card with line breaks (`\n`).
    Text { text: String },
}

/// Can it be undone? The bot has to say one of the three.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Undo {
    pub can: CanUndo,
    /// How, or why not. Needed with [`CanUndo::Yes`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanUndo {
    No,
    Yes,
    /// The bot says that it doesn't know. Not a value from a newer version.
    #[serde(rename = "unknown")]
    BotDoesntKnow,
}

/// Who may answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskAnswerers {
    /// The workspace's owner, and whoever has been an admin for a day.
    Admins,
}

/// A use of the bot that the server saw itself, in that channel. That the ask came of it is more
/// than the server knows, so a card says "After Lena used /order".
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case", deny_unknown_fields)]
pub enum AskAfter {
    Command {
        user: UserId,
        /// Without the `/`.
        name: String,
    },
    /// A button, a select, or something on a panel.
    Press { user: UserId },
}

impl AskAfter {
    pub fn user(&self) -> UserId {
        match self {
            Self::Command { user, .. } | Self::Press { user } => *user,
        }
    }
}

/// A card as it comes from the server. One with anything in it that this version doesn't know, or
/// that has no [fingerprint](AskCardDto::fingerprint), is [`Newer`](Self::Newer) as a whole: no
/// yes to it could count.
#[derive(Clone, PartialEq, Eq)]
pub enum AskCard {
    Known(Box<AskCardDto>),
    /// As it came, for the app's next version. Say "Needs a newer YAPP", without buttons.
    Newer(Value),
}

impl AskCard {
    /// The card, if this version can read all of it.
    pub fn known(&self) -> Option<&AskCardDto> {
        match self {
            Self::Known(card) => Some(card),
            Self::Newer(_) => None,
        }
    }
}

impl<'de> Deserialize<'de> for AskCard {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(from)?;
        Ok(match AskCardDto::deserialize(&value) {
            Ok(card) if card.fingerprint().is_ok() => Self::Known(Box::new(card)),
            _ => Self::Newer(value),
        })
    }
}

impl Serialize for AskCard {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Known(card) => card.serialize(to),
            Self::Newer(as_it_came) => as_it_came.serialize(to),
        }
    }
}

/// An ask on its message: the card, and what became of it. The same for everyone who reads the
/// channel. An app works out from your role whether to show the buttons, and the server decides.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskDto {
    pub card: AskCard,
    pub state: AskState,
    /// Whoever [`AskCardDto::after`] names, as they're called now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<UserDto>,
    /// The answer, once there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<AskAnswerDto>,
    /// When the bot fetched the yes.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub taken_at: Option<OffsetDateTime>,
    /// When it was over, unless that was the answer: done, failed, ran out, taken back, stopped
    /// or void.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub over_at: Option<OffsetDateTime>,
    /// The bot's last line: how it went, or why it took the ask back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_says: Option<String>,
}

/// Where an ask is. Only an open one can be answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskState {
    Open,
    /// Somebody said yes, and the bot hasn't fetched it.
    Yes,
    /// The bot fetched the yes, and hasn't said how it went.
    Begun,
    Done,
    /// The bot says that it didn't work.
    Failed,
    No,
    /// Nobody answered in time.
    RanOut,
    /// By the bot, before anyone answered.
    TakenBack,
    /// The app was stopped, or what it asked for isn't allowed any more.
    Stopped,
    /// A yes that can't be fetched any more, and never was.
    Void,
    /// A state from a newer server: shown without buttons. Never sent.
    #[serde(other)]
    Unknown,
}

/// Who answered, and what.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskAnswerDto {
    pub answer: YesOrNo,
    pub by: UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YesOrNo {
    Yes,
    No,
    /// An answer from a newer server: neither, and never to be read as a yes. Never sent.
    #[serde(other)]
    Unknown,
}

impl Known for YesOrNo {
    fn is_known(&self) -> bool {
        *self != Self::Unknown
    }
}

/// `POST /v1/bot/channels/{id}/asks`. What it says is refused where it can't be shown as it is
/// ([`AskCardError`]), and never mended: the bot's copy and the card stay the same.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAsk {
    /// Made up by the bot. Sent again with all the same in it, it's the same ask; with anything
    /// else in it, it's refused.
    pub client_ask_id: ClientAskId,
    /// Which of the manifest's actions it's for.
    pub action: String,
    /// This and what follows, as on [`AskCardDto`].
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub exactly: Exactly,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes: Option<String>,
    pub undo: Undo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// From a minute to seven days from now. None: for 24 hours.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub until: Option<OffsetDateTime>,
    /// The use of the bot that it's asking after, in this channel in the last 15 minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_id: Option<InteractionId>,
}

/// The answer to [`NewAsk`]: the card as it was frozen, to make the fingerprint from.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskMade {
    pub message_id: MessageId,
    pub card: AskCard,
}

/// `POST /v1/asks/{id}/answer`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerAsk {
    #[serde(deserialize_with = "crate::strict::known")]
    pub answer: YesOrNo,
    /// Of the card that was drawn. With another than the frozen one's, nothing happens.
    pub seen: AskFingerprint,
    /// A line with it, for everyone who reads the channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

/// `POST /v1/bot/asks/{id}/take`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeAsk {
    /// A new one for each try at doing the thing. The same one gets the yes again for a minute, in
    /// case the reply was lost; any other hears that it's taken.
    pub run: AskRunId,
}

/// A yes, handed out once. Do the thing with what's in here, not with a copy kept from before.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenAsk {
    /// Its action is what to do.
    pub card: AskCard,
    /// The one that was said yes to. The bot kit makes it from `card` too, and compares.
    pub fingerprint: AskFingerprint,
}

/// `POST /v1/bot/asks/{id}/result`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskResult {
    pub went: HowItWent,
    /// One line, shown as the bot's word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HowItWent {
    Done,
    Failed,
}

/// `DELETE /v1/bot/asks/{id}`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeBackAsk {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

/// `ask.answered`: somebody said yes or no. Not who: a bot may not know the members.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskAnsweredData {
    pub ask_id: AskId,
    pub client_ask_id: ClientAskId,
    pub channel_id: ChannelId,
    pub answer: YesOrNo,
    /// The line that came with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

/// `ask.over`: it ended without an answer, or its yes is void.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskOverData {
    pub ask_id: AskId,
    pub client_ask_id: ClientAskId,
    pub channel_id: ChannelId,
    pub state: AskState,
}

/// `Debug` that names the ask, or only the type, and leaves the words out.
macro_rules! without_the_words {
    ($($type:ident $(($field:ident))?),+ $(,)?) => {$(
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($type))
                    $(.field(stringify!($field), &self.$field))?
                    .finish_non_exhaustive()
            }
        }
    )+};
}

without_the_words!(
    AskCardDto(ask_id),
    Exactly,
    Undo(can),
    AskAfter,
    AskCard,
    AskDto(state),
    AskAnswerDto(answer),
    NewAsk(client_ask_id),
    AskMade(message_id),
    AnswerAsk(answer),
    TakenAsk(fingerprint),
    AskResult(went),
    AskAnsweredData(ask_id),
    TakeBackAsk,
);
