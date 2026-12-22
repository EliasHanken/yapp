//! Native polls from the client (#161): post one, vote, close, edit and see who voted.
//! A vote shows at once ([`pending`]): if the server refuses it, the poll goes back to
//! what the server last said. Counts from others arrive live (`poll.changed`, applied
//! by the engine) and are kept in the cache with the message.

mod api;
pub mod form;
mod pending;
pub mod present;

pub(crate) use pending::Pending;
pub use pending::shown;

use yapp_domain::{ChannelId, ClientMessageId, MessageId, PollOptionId};
use yapp_protocol::http::PostMessageRequest;
use yapp_protocol::polls::{EditPollRequest, NewPoll, OptionVoters, PollDto};

use crate::cache::PollChanged;
use crate::client::{ClientEvent, ClientHandle};
use crate::error::Result;

/// Which poll: the message it's on, where that is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollAt {
    pub channel: ChannelId,
    pub message: MessageId,
    /// The thread the message is a reply in, if it is one.
    pub thread_root: Option<MessageId>,
}

/// Where a new poll goes, beyond its channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PollPlace {
    /// In the thread under this message.
    pub thread_root: Option<MessageId>,
    /// Answering this message.
    pub reply_to: Option<MessageId>,
}

impl ClientHandle {
    /// Post `poll` in `channel`. It needs a connection (it isn't queued), and shows once
    /// the server has it.
    pub async fn send_poll(
        &self,
        channel: ChannelId,
        place: PollPlace,
        poll: NewPoll,
    ) -> Result<()> {
        let req = PostMessageRequest {
            client_message_id: ClientMessageId::new(),
            body: String::new(),
            attachment_ids: Vec::new(),
            reply_to: place.reply_to,
            gif: None,
            thread_root: place.thread_root,
            also_in_channel: false,
            poll: Some(poll),
            silent: false,
            thread_read_seq: self.shared.thread_read_seq(place.thread_root)?,
        };
        let sent = self.shared.api.post_message(channel, &req).await?;
        let delta = self.shared.cache.apply_messages(vec![sent]).await?;
        self.shared.applied(&delta);
        Ok(())
    }

    /// `held` (a message's poll as the cache has it) as it should show: with a vote of
    /// yours that's on its way.
    pub fn poll_shown(&self, message: MessageId, held: &PollDto) -> PollDto {
        shown(held, self.shared.polls.picks(message).as_deref())
    }

    /// Vote for (`on`) or take back your vote for `option` in the poll at `at`, `held`
    /// as the cache has it. Shown at once; if the server refuses, it goes back and the
    /// error says why.
    pub async fn vote(
        &self,
        at: PollAt,
        held: &PollDto,
        option: PollOptionId,
        on: bool,
    ) -> Result<()> {
        let before = self.poll_shown(at.message, held);
        let picks = held
            .choice
            .after_vote(before.mine.as_deref().unwrap_or_default(), &option, on);
        let ticket = self.shared.polls.start(at.message, picks);
        self.poll_changed(at);
        let answer = self
            .shared
            .api
            .vote(at.channel, at.message, option, on)
            .await;
        let stored = match answer {
            Ok(answer) => {
                (self.shared.cache)
                    .apply_own_poll(at.message, answer.rev, answer.poll)
                    .await
            }
            Err(e) => Err(e.into()),
        };
        if self.shared.polls.finish(at.message, ticket) {
            self.poll_changed(at);
        }
        stored.map(drop)
    }

    /// Close your poll at `at` now.
    pub async fn close_poll(&self, at: PollAt) -> Result<()> {
        let answer = self.shared.api.close_poll(at.channel, at.message).await?;
        let changed = (self.shared.cache)
            .apply_own_poll(at.message, answer.rev, answer.poll)
            .await?;
        if changed.is_some() {
            self.poll_changed(at);
        }
        Ok(())
    }

    /// Change your poll's question, and its options while nobody has voted (`None`
    /// keeps them).
    pub async fn edit_poll(
        &self,
        at: PollAt,
        question: &str,
        options: Option<Vec<String>>,
    ) -> Result<()> {
        let req = EditPollRequest {
            question: question.to_owned(),
            options,
        };
        let edited = self
            .shared
            .api
            .edit_poll(at.channel, at.message, &req)
            .await?;
        let delta = self.shared.cache.apply_messages(vec![edited]).await?;
        self.shared.applied(&delta);
        Ok(())
    }

    /// Who picked each option of the poll at `at`, in its order.
    pub async fn poll_voters(&self, at: PollAt) -> Result<Vec<OptionVoters>> {
        Ok(self.shared.api.poll_voters(at.channel, at.message).await?)
    }

    fn poll_changed(&self, at: PollAt) {
        announce(
            &self.shared.events,
            at.channel,
            PollChanged {
                thread_root: at.thread_root,
            },
        );
    }
}

/// Tell the app a poll in `channel` changed: the channel's rows, and its thread's.
pub(crate) fn announce(
    events: &tokio::sync::broadcast::Sender<ClientEvent>,
    channel: ChannelId,
    changed: PollChanged,
) {
    let _ = events.send(ClientEvent::MessagesChanged {
        channel_id: channel,
    });
    if let Some(root) = changed.thread_root {
        let _ = events.send(ClientEvent::ThreadChanged {
            channel_id: channel,
            root,
        });
    }
}
