//! What the bot asks of the server, so its rules can be tested without one.

use std::future::Future;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use yapp_bot::types::{ChannelId, ClientMessageId, ErrorCode, MessageId, UserId};
use yapp_bot::{Client, Error, Message, Result};

pub trait Server: Send + Sync + 'static {
    fn now(&self) -> OffsetDateTime;

    fn stored<T: DeserializeOwned + Send>(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<T>>> + Send;

    fn store<T: Serialize + Sync>(
        &self,
        key: &str,
        value: &T,
    ) -> impl Future<Output = Result<()>> + Send;

    fn forget(&self, key: &str) -> impl Future<Output = Result<()>> + Send;

    /// Which of `people` can still read `channel`.
    fn readers(
        &self,
        channel: ChannelId,
        people: &[UserId],
    ) -> impl Future<Output = Result<Vec<UserId>>> + Send;

    fn edit(
        &self,
        channel: ChannelId,
        message: MessageId,
        new: Message,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Whether its own `message` in `channel` is there, which changes nothing about it; not
    /// either if the bot lost the channel.
    fn is_there(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> impl Future<Output = Result<bool>> + Send;

    /// Post `message` once, however often it's tried with this `id`.
    fn post_once(
        &self,
        channel: ChannelId,
        id: ClientMessageId,
        message: Message,
    ) -> impl Future<Output = Result<()>> + Send;
}

impl Server for Client {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    async fn stored<T: DeserializeOwned + Send>(&self, key: &str) -> Result<Option<T>> {
        Client::stored(self, key).await
    }

    async fn store<T: Serialize + Sync>(&self, key: &str, value: &T) -> Result<()> {
        Client::store(self, key, value).await
    }

    async fn forget(&self, key: &str) -> Result<()> {
        Client::forget(self, key).await
    }

    async fn readers(&self, channel: ChannelId, people: &[UserId]) -> Result<Vec<UserId>> {
        Client::readers(self, channel, people).await
    }

    async fn edit(&self, channel: ChannelId, message: MessageId, new: Message) -> Result<()> {
        Client::edit(self, channel, message, new).await.map(drop)
    }

    /// A bot that can't read messages can't ask for one. An edit that leaves nothing is
    /// refused, but only once the message was found (`apps/server/tests/bot_api.rs`:
    /// `an_edit_that_leaves_nothing_tells_a_message_from_a_deleted_one`).
    async fn is_there(&self, channel: ChannelId, message: MessageId) -> Result<bool> {
        match Client::edit(self, channel, message, Message::default()).await {
            Err(Error::Api { status: 404, .. }) => Ok(false),
            Ok(_) | Err(Error::Api { status: 400, .. }) => Ok(true),
            Err(e) => Err(e),
        }
    }

    async fn post_once(
        &self,
        channel: ChannelId,
        id: ClientMessageId,
        message: Message,
    ) -> Result<()> {
        Client::post_once(self, channel, id, message)
            .await
            .map(drop)
    }
}

/// What an error means for a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The card was deleted, or the bot lost its channel: the game is gone.
    Gone,
    /// The server won't have it, now or later.
    Never,
    /// Try again after this long.
    Later(Duration),
}

/// Whether the server certainly did nothing: it said no, rather than nothing at all.
pub fn turned_away(e: &Error) -> bool {
    matches!(e, Error::Api { status, .. } if (400..500).contains(status))
}

/// How long to wait when the server doesn't say.
const A_WHILE: Duration = Duration::from_secs(5);

impl From<Error> for Trouble {
    fn from(e: Error) -> Trouble {
        let trouble = match &e {
            Error::Api {
                retry_after, code, ..
            } if *code == ErrorCode::RateLimited => {
                Trouble::Later(retry_after.unwrap_or(A_WHILE).max(Duration::from_secs(1)))
            }
            Error::Api { status: 404, .. } => Trouble::Gone,
            // 401 ends the bot; one with a new token takes over.
            Error::Api { status, .. } if (400..500).contains(status) && *status != 401 => {
                Trouble::Never
            }
            _ => Trouble::Later(A_WHILE),
        };
        tracing::debug!(error = %e, ?trouble, "the server said no to an official bot");
        trouble
    }
}
