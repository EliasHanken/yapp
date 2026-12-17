//! An interaction: a person used one of the bot's commands or pressed one of its buttons
//! (ADR-0016 section 7). The bot answers it **once**, within three seconds: in the
//! channel, only to that person, or with a bare acknowledgement. Each way of answering
//! takes the interaction by value, so answering twice doesn't compile, and each gives up
//! (with [`Error::Expired`]) rather than send an answer that would arrive too late.

use time::OffsetDateTime;
use yapp_domain::{ChannelId, InteractionId, MessageId};
use yapp_protocol::bot::{BotMemberDto, BotMessageDto};
use yapp_protocol::interactions::{BotAnswerRequest, InteractionAction, InteractionData};

use crate::api::Client;
use crate::error::{Error, Result};
use crate::message::{Message, split_custom_id};

/// One use of the bot, waiting for its answer.
#[derive(Debug)]
pub struct Interaction {
    data: InteractionData,
    client: Client,
}

impl Interaction {
    pub(crate) fn new(data: InteractionData, client: Client) -> Interaction {
        Interaction { data, client }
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

    /// The answer must be in by then.
    pub fn expires_at(&self) -> OffsetDateTime {
        self.data.expires_at
    }

    /// What follows a command's name (`2d6` in `/roll 2d6`); empty for a button.
    pub fn text(&self) -> &str {
        match &self.data.action {
            InteractionAction::Command { text, .. } => text,
            _ => "",
        }
    }

    /// The data after the route in a button's or select's `custom_id` (`2d6` in
    /// `roll-again:2d6`); empty for a command.
    pub fn custom_data(&self) -> &str {
        match &self.data.action {
            InteractionAction::Button { custom_id, .. }
            | InteractionAction::Select { custom_id, .. }
            | InteractionAction::WidgetButton { custom_id, .. } => split_custom_id(custom_id).1,
            InteractionAction::Command { .. } => "",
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

    /// The widget whose button was pressed.
    pub fn widget_id(&self) -> Option<&str> {
        match &self.data.action {
            InteractionAction::WidgetButton { widget_id, .. } => Some(widget_id),
            _ => None,
        }
    }

    /// A client for anything else the bot does while answering (setting a widget,
    /// editing a message).
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Answer in the channel, as the bot, for everyone to see (`messages:write`; buttons
    /// also need `commands`).
    pub async fn reply(self, message: impl Into<Message>) -> Result<BotMessageDto> {
        let message = message.into();
        let answer = BotAnswerRequest {
            body: Some(message.body),
            components: message.components,
            ephemeral: false,
        };
        self.send(&answer).await?.message.ok_or_else(|| {
            Error::Decode("an answer in the channel came back without its message".into())
        })
    }

    /// Answer only to the person ("only you can see this"): text, never stored.
    pub async fn reply_private(self, body: impl Into<String>) -> Result<()> {
        let answer = BotAnswerRequest {
            body: Some(body.into()),
            components: Vec::new(),
            ephemeral: true,
        };
        self.send(&answer).await.map(drop)
    }

    /// Acknowledge without a word (say, after updating a widget).
    pub async fn ack(self) -> Result<()> {
        self.send(&BotAnswerRequest::default()).await.map(drop)
    }

    async fn send(
        &self,
        answer: &BotAnswerRequest,
    ) -> Result<yapp_protocol::interactions::BotAnswerResponse> {
        self.client
            .answer(self.data.interaction_id, self.data.expires_at, answer)
            .await
    }
}
