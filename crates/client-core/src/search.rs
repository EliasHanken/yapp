//! Server-side search (M1 slice 8): every channel you can read, not only what's cached.
//! A hit can be brought into view by loading history back to it, so the channel shows
//! one unbroken stretch from the hit to the newest message.

use yapp_domain::{ChannelId, MessageId, Seq, WorkspaceId};
use yapp_protocol::http::SearchResponse;

use crate::client::ClientHandle;
use crate::error::ClientError;

/// How many pages of older history [`ClientHandle::reveal`] loads at most (each up to
/// the API's page size), so a hit years back doesn't download a whole channel.
pub const MAX_REVEAL_PAGES: usize = 20;

/// What [`ClientHandle::reveal`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revealed {
    /// Cached now, with this local id, in one unbroken stretch to the newest message.
    Here(i64),
    /// Further back than [`MAX_REVEAL_PAGES`] pages.
    TooFarBack,
    /// Newer than what's cached (it arrives with the live updates), or gone.
    NotHereYet,
}

/// Where to search: everywhere you can read, or narrowed to a workspace or channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchScope {
    pub workspace: Option<WorkspaceId>,
    pub channel: Option<ChannelId>,
}

impl ClientHandle {
    /// Messages matching every word of `query` (each as a word or its start), newest
    /// first; `before` pages back from a hit. Needs a connection.
    pub async fn search_messages(
        &self,
        query: &str,
        scope: SearchScope,
        before: Option<MessageId>,
    ) -> Result<SearchResponse, ClientError> {
        Ok(self.shared.api.search(query, scope, before).await?)
    }

    /// Load `channel`'s history back to `message` (at `seq`) so it can be shown.
    pub async fn reveal(
        &self,
        channel: ChannelId,
        message: MessageId,
        seq: Seq,
    ) -> Result<Revealed, ClientError> {
        let found = |local: Option<i64>| local.map_or(Revealed::NotHereYet, Revealed::Here);
        for _ in 0..=MAX_REVEAL_PAGES {
            let reached = match self.shared.cache.older_cursor(channel)? {
                None => true,
                Some(start) => start <= seq,
            };
            if reached && self.shared.cache.has_sent_messages(channel)? {
                return Ok(found(self.shared.cache.local_id_of(message)?));
            }
            if self.load_older(channel).await? == 0 {
                return Ok(found(self.shared.cache.local_id_of(message)?));
            }
        }
        Ok(Revealed::TooFarBack)
    }
}
