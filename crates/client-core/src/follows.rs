//! Following threads and reading them (ADR-0015, slice 6b): the server keeps who follows
//! which thread and how far they've read it (`threads.follow.v1`); this device holds a
//! copy, kept by `thread.state` frames and the list fetched on connecting, and counts a
//! followed thread's unread replies from the replies it holds.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::ThreadStateDto;

use crate::cache::{FollowedThread, ThreadFollow};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::Result;

/// The threads whose state a `thread.state` changed while the followed list was on its
/// way: the list, older than that, mustn't undo it.
#[derive(Default)]
pub(crate) struct Meanwhile(Mutex<Option<HashSet<MessageId>>>);

impl Meanwhile {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HashSet<MessageId>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn start(&self) {
        self.lock().get_or_insert_with(HashSet::new);
    }

    fn note(&self, root: MessageId) {
        if let Some(changed) = self.lock().as_mut() {
            changed.insert(root);
        }
    }

    fn finish(&self) -> HashSet<MessageId> {
        self.lock().take().unwrap_or_default()
    }
}

impl Shared {
    fn follows_changed(&self) {
        let _ = self.events.send(ClientEvent::ThreadFollowsChanged);
    }

    /// Your state in a thread changed (here or on another device). A thread you now
    /// follow is caught up, as one you're in is.
    pub(crate) async fn thread_state(&self, state: ThreadStateDto) -> Result<()> {
        self.follow_fetch.note(state.root_id);
        let (channel, root, following) = (state.channel_id, state.root_id, state.following);
        if self.cache.apply_thread_state(state).await? {
            self.follows_changed();
            if following {
                self.catch_up_followed(channel, root)?;
            }
        }
        Ok(())
    }

    /// Fetch the threads you follow (on connecting: changes made meanwhile weren't
    /// heard), with their roots and summaries, and catch those behind up.
    pub(crate) async fn refresh_followed(&self) -> Result<()> {
        self.follow_fetch.start();
        let listed = match self.api.followed_threads().await {
            Ok(listed) => listed,
            Err(e) => {
                self.follow_fetch.finish();
                return Err(e.into());
            }
        };
        let threads: Vec<(ChannelId, MessageId)> = listed
            .iter()
            .map(|t| (t.root.channel_id, t.root.id))
            .collect();
        let roots = listed.iter().map(|t| t.root.clone()).collect();
        self.cache.apply_messages(roots).await?;
        let meanwhile = self.follow_fetch.finish();
        self.cache.replace_followed(listed, &meanwhile).await?;
        self.follows_changed();
        for (channel, root) in threads {
            crate::threads::summary_arrived(self, channel, root);
        }
        Ok(())
    }

    /// Queue the thread under `root` to be caught up if it's behind, or if not even
    /// its summary is held.
    fn catch_up_followed(&self, channel: ChannelId, root: MessageId) -> Result<()> {
        if self.cache.thread_cursor(root)?.is_none() {
            self.lock_catch_up().want((channel, root));
        } else {
            crate::threads::summary_arrived(self, channel, root);
        }
        Ok(())
    }
}

impl ClientHandle {
    /// Whether the server keeps thread follows and read marks (`threads.follow.v1`):
    /// offer Follow, the Threads list and unread replies only then.
    pub fn server_has_thread_follows(&self) -> bool {
        self.shared.server_thread_follows.load(Ordering::Relaxed)
    }

    /// Your state in the thread under `root`, as held here; `None` until you've
    /// followed or read it.
    pub fn thread_follow(&self, root: MessageId) -> Result<Option<ThreadFollow>> {
        self.shared.cache.thread_follow(root)
    }

    /// Others' replies you haven't read in the thread under `root`, of those held here;
    /// 0 unless you follow it.
    pub fn thread_unread(&self, root: MessageId) -> Result<u32> {
        self.shared.cache.thread_unread(root, self.shared.user.id)
    }

    /// The threads you follow, the one replied to last first.
    pub fn followed_threads(&self) -> Result<Vec<FollowedThread>> {
        self.shared.cache.followed_threads(self.shared.user.id)
    }

    /// Follow the thread under `root` in `channel` (`on`) or unfollow it, on all your
    /// devices. Needs a connection and a server with thread follows.
    pub async fn set_thread_following(
        &self,
        channel: ChannelId,
        root: MessageId,
        on: bool,
    ) -> Result<()> {
        self.shared.api.follow_thread(channel, root, on).await?;
        // The server says so to every device; this one needn't wait for it.
        let read_seq = self
            .thread_follow(root)?
            .map_or(yapp_domain::Seq::ZERO, |f| f.read_seq);
        self.shared
            .thread_state(ThreadStateDto {
                channel_id: channel,
                root_id: root,
                following: on,
                read_seq,
            })
            .await
    }

    /// You've read the thread under `root` up to its newest reply held here: at once on
    /// this device, and on the server (so on your others) when the server keeps read
    /// marks and this is online; a failure there is only logged.
    pub async fn read_thread(&self, channel: ChannelId, root: MessageId) -> Result<()> {
        let Some(seq) = self.shared.cache.mark_thread_read_to_newest(root).await? else {
            return Ok(());
        };
        self.shared.follows_changed();
        if self.server_has_thread_follows()
            && let Err(e) = self.shared.api.mark_thread_read(channel, root, seq).await
        {
            tracing::debug!(error = %e, "telling the server a thread was read failed");
        }
        Ok(())
    }
}
