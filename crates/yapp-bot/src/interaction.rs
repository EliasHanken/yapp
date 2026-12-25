//! An interaction: a person used one of the bot's commands or pressed one of its buttons
//! (ADR-0016 section 7). The bot answers it **once**: in the channel, only to that person, or
//! with a bare acknowledgement. Each way of answering takes the interaction by value, so
//! answering twice doesn't compile, and each gives up (with [`Error::Expired`]) rather than
//! send an answer that would arrive too late.
//!
//! **Take your time.** An answer is due within three seconds, but a handler needn't know: if
//! it hasn't answered after two, the bot asks for more by itself. It then has two minutes
//! from the use, and the app shows that the bot is at work. If the handler fails by then, the
//! person is told; if it ends without an answer, the use is acknowledged.
//! - That works for whatever waits with `.await`. A long computation belongs in
//!   `tokio::task::spawn_blocking`, or nothing else in the bot gets a turn meanwhile.
//! - A server from before this keeps to three seconds.
//! - If you hand the interaction to a task of your own and return, call [`Interaction::later`]
//!   first.

use std::sync::Arc;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, InteractionId, MessageId};
use yapp_protocol::bot::{BotMemberDto, BotMessageDto};
use yapp_protocol::http::ErrorCode;
use yapp_protocol::interactions::{
    BotAnswerRequest, ChannelRefDto, InteractionAction, InteractionData, OptionValue,
    OptionValueDto,
};

use crate::api::Client;
use crate::error::{Error, Result};
use crate::later::Answering;
use crate::message::{Message, split_custom_id};

/// What someone is told for whom the bot may not post: their role doesn't let them start
/// things there, or they were timed out since.
pub const PRIVATE_ONLY: &str =
    "You can't start things in this channel right now, so nothing was posted.";

/// One use of the bot, waiting for its answer.
#[derive(Debug)]
pub struct Interaction {
    data: InteractionData,
    client: Client,
    answering: Arc<Answering>,
}

impl Interaction {
    pub(crate) fn new(data: InteractionData, client: Client) -> Interaction {
        let answering = Arc::new(Answering::new(data.expires_at));
        Interaction {
            data,
            client,
            answering,
        }
    }

    /// What it takes to ask for more time while a handler has it.
    pub(crate) fn answering(&self) -> (Arc<Answering>, Client, InteractionData) {
        let answering = Arc::clone(&self.answering);
        (answering, self.client.clone(), self.data.clone())
    }

    /// Everything the event said.
    pub fn data(&self) -> &InteractionData {
        &self.data
    }

    pub fn id(&self) -> InteractionId {
        self.data.interaction_id
    }

    /// Who did it.
    pub fn user(&self) -> &BotMemberDto {
        &self.data.user
    }

    /// Where.
    pub fn channel_id(&self) -> ChannelId {
        self.data.channel_id
    }

    /// The answer must be in by then: later than at first, once the bot asked for more time.
    pub fn expires_at(&self) -> OffsetDateTime {
        self.answering.until()
    }

    /// Say that the answer takes longer than three seconds: it's due two minutes after the
    /// use then. The bot does this by itself while a handler is at work; it's for a handler
    /// that knows at once, or gives the interaction to a task of its own.
    pub async fn later(&self) -> Result<()> {
        self.answering.later(&self.client, &self.data).await
    }

    /// What follows a command's name (`2d6` in `/roll 2d6`); empty for a button.
    pub fn text(&self) -> &str {
        match &self.data.action {
            InteractionAction::Command { text, .. } => text,
            _ => "",
        }
    }

    /// A command's options, checked by the server, in the manifest's order; the empty
    /// optional ones are left out (M3 slice 11).
    pub fn options(&self) -> &[OptionValueDto] {
        match &self.data.action {
            InteractionAction::Command { options, .. } => options,
            _ => &[],
        }
    }

    /// Option `name`'s value, if it was given.
    pub fn option(&self, name: &str) -> Option<&OptionValue> {
        self.options()
            .iter()
            .find(|o| o.name == name)
            .map(|o| &o.value)
    }

    /// A `text` option.
    pub fn text_option(&self, name: &str) -> Option<&str> {
        match self.option(name)? {
            OptionValue::Text { text } => Some(text),
            _ => None,
        }
    }

    /// A `number` option.
    pub fn number_option(&self, name: &str) -> Option<f64> {
        match self.option(name)? {
            OptionValue::Number { number } => number.as_f64(),
            _ => None,
        }
    }

    /// A `person` option: a member of the workspace.
    pub fn person_option(&self, name: &str) -> Option<&BotMemberDto> {
        match self.option(name)? {
            OptionValue::Person { user } => Some(user),
            _ => None,
        }
    }

    /// A `channel` option: one the person who used the command can see.
    pub fn channel_option(&self, name: &str) -> Option<&ChannelRefDto> {
        match self.option(name)? {
            OptionValue::Channel { channel } => Some(channel),
            _ => None,
        }
    }

    /// A `choice` option, as the manifest writes it.
    pub fn choice_option(&self, name: &str) -> Option<&str> {
        match self.option(name)? {
            OptionValue::Choice { choice } => Some(choice),
            _ => None,
        }
    }

    /// A `time` option: an instant ahead, within a year.
    pub fn time_option(&self, name: &str) -> Option<OffsetDateTime> {
        match self.option(name)? {
            OptionValue::Time { at } => Some(*at),
            _ => None,
        }
    }

    /// The data after the route in a button's or select's `custom_id` (`2d6` in
    /// `roll-again:2d6`); empty for a command.
    pub fn custom_data(&self) -> &str {
        match &self.data.action {
            InteractionAction::Button { custom_id, .. }
            | InteractionAction::Select { custom_id, .. }
            | InteractionAction::WidgetButton { custom_id, .. } => split_custom_id(custom_id).1,
            InteractionAction::Command { .. } | InteractionAction::Unknown => "",
        }
    }

    /// The option chosen in a select.
    pub fn value(&self) -> Option<&str> {
        match &self.data.action {
            InteractionAction::Select { value, .. } => Some(value),
            _ => None,
        }
    }

    /// The message whose button or select was used.
    pub fn message_id(&self) -> Option<MessageId> {
        match &self.data.action {
            InteractionAction::Button { message_id, .. }
            | InteractionAction::Select { message_id, .. } => Some(*message_id),
            _ => None,
        }
    }

    /// The widget or panel whose button was pressed.
    pub fn widget_id(&self) -> Option<&str> {
        match &self.data.action {
            InteractionAction::WidgetButton { widget_id, .. } => Some(widget_id),
            _ => None,
        }
    }

    /// The row whose button was pressed on a panel, by the id its [`crate::Row`] got.
    pub fn row(&self) -> Option<&str> {
        match &self.data.action {
            InteractionAction::WidgetButton { row, .. } => row.as_deref(),
            _ => None,
        }
    }

    /// Whoever pressed may look at this widget or panel, but only some roles may start
    /// things in the channel: what you'd post there with [`Self::reply`] or
    /// [`Self::reply_and_show`] is refused, and they're told so privately. Ask before you
    /// begin something that needs a message, a game say. [`Self::reply_private`] always works.
    pub fn private_only(&self) -> bool {
        matches!(
            self.data.action,
            InteractionAction::WidgetButton {
                private_only: true,
                ..
            }
        )
    }

    /// A client for anything else the bot does while answering (setting a widget,
    /// editing a message).
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Answer in the channel, as the bot, for everyone to see (`messages:write`; buttons
    /// also need `commands`). While someone is only trying a panel, a press on it posts
    /// nothing: that's [`Error::OnlyTried`].
    pub async fn reply(self, message: impl Into<Message>) -> Result<BotMessageDto> {
        self.post(message.into(), false).await
    }

    /// [`Self::reply`], and take whoever pressed to it: from a button on a panel to what it
    /// began in the chat. Only a press on a panel can.
    pub async fn reply_and_show(self, message: impl Into<Message>) -> Result<BotMessageDto> {
        self.post(message.into(), true).await
    }

    async fn post(self, message: Message, take_there: bool) -> Result<BotMessageDto> {
        let message = self.client.fitted(message).await;
        let answer = BotAnswerRequest {
            body: Some(message.body),
            components: message.components,
            take_there,
            ..BotAnswerRequest::default()
        };
        match self.send(&answer).await {
            Ok(answered) => answered.message.ok_or(Error::OnlyTried),
            Err(e) if e.is(ErrorCode::PrivateOnly) => {
                // They may be gone from the channel altogether: then there's nobody to tell.
                if let Err(e) = self.reply_private(PRIVATE_ONLY).await {
                    tracing::debug!(error = %e, "can't tell who pressed that they may not");
                }
                Err(Error::PrivateOnly)
            }
            Err(e) => Err(e),
        }
    }

    /// Answer only to the person ("only you can see this"): text, never stored.
    pub async fn reply_private(self, body: impl Into<String>) -> Result<()> {
        let answer = BotAnswerRequest {
            body: Some(body.into()),
            ephemeral: true,
            ..BotAnswerRequest::default()
        };
        self.send(&answer).await.map(drop)
    }

    /// Change the message whose button or select this came from to `message` (its own
    /// messages only, `messages:write`), then acknowledge: the reply updates in place
    /// instead of adding another. A command has no message to change: that's an error.
    pub async fn update(self, message: impl Into<Message>) -> Result<BotMessageDto> {
        let Some(on) = self.message_id() else {
            return Err(Error::NotOnAMessage);
        };
        let updated = self.client.edit(self.channel_id(), on, message).await?;
        self.ack().await?;
        Ok(updated)
    }

    /// Acknowledge without a word (say, after updating a widget).
    pub async fn ack(self) -> Result<()> {
        self.send(&BotAnswerRequest::default()).await.map(drop)
    }

    async fn send(
        &self,
        answer: &BotAnswerRequest,
    ) -> Result<yapp_protocol::interactions::BotAnswerResponse> {
        self.answering.send(&self.client, &self.data, answer).await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::secret::BotToken;
    use time::macros::datetime;
    use yapp_domain::UserId;

    fn used(options: Vec<OptionValueDto>) -> Interaction {
        let who = BotMemberDto {
            id: UserId::new(),
            username: "bob".into(),
            display_name: "Bob".into(),
            avatar: None,
            bot: false,
        };
        let data = InteractionData {
            interaction_id: InteractionId::new(),
            channel_id: ChannelId::new(),
            user: who,
            expires_at: datetime!(2026-12-16 10:00 UTC),
            action: InteractionAction::Command {
                name: "remind".into(),
                text: String::new(),
                options,
            },
        };
        let token = BotToken::new("yapp_b_test-token").unwrap();
        Interaction::new(data, Client::new("http://127.0.0.1:7171", token).unwrap())
    }

    #[test]
    fn a_commands_options_read_by_name_and_kind() {
        let at = datetime!(2026-12-17 8:00 UTC);
        let i = used(vec![
            OptionValueDto {
                name: "when".into(),
                value: OptionValue::Time { at },
            },
            OptionValueDto {
                name: "n".into(),
                value: OptionValue::Number {
                    number: serde_json::Number::from(3),
                },
            },
            OptionValueDto {
                name: "what".into(),
                value: OptionValue::Text {
                    text: "stretch".into(),
                },
            },
        ]);
        assert_eq!(i.time_option("when"), Some(at));
        assert_eq!(i.number_option("n"), Some(3.0));
        assert_eq!(i.text_option("what"), Some("stretch"));
        assert_eq!(i.text_option("when"), None, "not text");
        assert_eq!(i.person_option("who"), None, "not given");
    }

    #[tokio::test]
    async fn a_command_has_no_message_to_update() {
        // Refused before anything is sent: the client's address has nothing behind it.
        let err = used(vec![]).update("rolled again").await.unwrap_err();
        assert!(matches!(err, Error::NotOnAMessage), "{err}");
    }
}
