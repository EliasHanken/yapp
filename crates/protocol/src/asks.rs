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
//! Only the card is here so far. Asking, answering and fetching the yes come with the server's side.
//!
//! Not to be mixed up with [`crate::ask`]: there a person asks a bot, aloud.
//!
//! None of these types writes a card's text out for a log.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use time::OffsetDateTime;
use yapp_domain::{AskId, ChannelId, UserId};

mod fingerprint;

pub use fingerprint::{
    ASK_FORMAT, AskCardError, AskFingerprint, MAX_ASK_ACTION_CHARS, MAX_ASK_ACTION_TITLE_CHARS,
    MAX_ASK_HOW_CHARS, MAX_ASK_TEXT_CHARS, MAX_ASK_TITLE_CHARS, MAX_ASK_TO_CHARS,
    MAX_ASK_WHY_CHARS, MAX_ASK_YES_CHARS, NotAFingerprint,
};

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

without_the_words!(AskCardDto(ask_id), Exactly, Undo(can), AskAfter, AskCard,);
