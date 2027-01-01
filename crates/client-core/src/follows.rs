//! Following threads and reading them (ADR-0015, slice 6b): the server keeps who follows
//! which thread and how far they've read it (`threads.follow.v1`); this device holds a
//! copy, kept by `thread.state` frames and the list fetched on connecting, and counts a
//! followed thread's unread replies from the replies it holds. Follow and Unfollow show on
//! the click, and go back if the server says no ([`crate::at_once`]).

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::ThreadStateDto;

use crate::api::ApiError;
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

    /// Start recording, afresh: until the returned recording is finished or dropped
    /// (on any way out of the fetch).
    fn start(&self) -> Recording<'_> {
        *self.lock() = Some(HashSet::new());
        Recording(self)
    }

    fn note(&self, root: MessageId) {
        if let Some(changed) = self.lock().as_mut() {
            changed.insert(root);
        }
    }
}

/// A fetch of the followed list under way; recording stops when it's dropped.
pub(crate) struct Recording<'a>(&'a Meanwhile);

impl Recording<'_> {
    /// Stop recording: the threads whose state changed meanwhile.
    fn finish(self) -> HashSet<MessageId> {
        self.0.lock().take().unwrap_or_default()
    }
}

impl Drop for Recording<'_> {
    fn drop(&mut self) {
        self.0.lock().take();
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
    /// heard), with their roots and summaries, and catch those behind up. What you read
    /// here that the server hasn't heard of, read offline, it's told now.
    pub(crate) async fn refresh_followed(&self) -> Result<()> {
        let recording = self.follow_fetch.start();
        let listed = self.api.followed_threads().await?;
        let threads: Vec<(ChannelId, MessageId)> = listed
            .iter()
            .map(|t| (t.root.channel_id, t.root.id))
            .collect();
        let roots = listed.iter().map(|t| t.root.clone()).collect();
        self.cache.apply_messages(roots).await?;
        let meanwhile = recording.finish();
        let ahead = self.cache.replace_followed(listed, &meanwhile).await?;
        self.follows_changed();
        for (channel, root) in threads {
            crate::threads::summary_arrived(self, channel, root);
        }
        for (channel, root, seq) in ahead {
            match self.api.mark_thread_read(channel, root, seq).await {
                // Gone, or not yours to read any more.
                Err(ApiError::Status {
                    status: 400 | 403 | 404,
                    ..
                }) => tracing::debug!(%root, "the server refused a thread's read mark"),
                sent => sent?,
            }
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

    /// Pretend the server has followed threads, until it says what it has.
    #[cfg(feature = "testing")]
    pub fn pretend_thread_follows(&self) {
        (self.shared.server_thread_follows).store(true, Ordering::Relaxed);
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

    /// The threads you follow, the one replied to last first, also those you're
    /// [leaving](FollowedThread::leaving). One you've just followed counts its unread once
    /// the server has answered.
    pub fn followed_threads(&self) -> Result<Vec<FollowedThread>> {
        // Looked at first, as in [`crate::at_once::Over`].
        let changed = self.shared.following.now();
        let mut threads = self.shared.cache.followed_threads(self.shared.user.id)?;
        for (root_id, (channel_id, on)) in changed {
            match threads.iter_mut().find(|t| t.root_id == root_id) {
                Some(held) => held.leaving = !on,
                None if on => threads.push(FollowedThread {
                    channel_id,
                    root_id,
                    unread: 0,
                    leaving: false,
                }),
                None => {}
            }
        }
        Ok(threads)
    }

    /// Whether the thread under `root` shows as followed.
    pub fn follows_thread(&self, root: MessageId) -> bool {
        let yours = self.shared.following.shown(&root);
        yours.map_or_else(
            || matches!(self.thread_follow(root), Ok(Some(f)) if f.following),
            |(_, on)| on,
        )
    }

    /// Follow the thread under `root` in `channel` (`on`) or unfollow it, on all your
    /// devices. Needs a connection and a server with thread follows. It shows here from this
    /// call on, before what it returns is awaited, and goes back if the server refuses.
    pub fn set_thread_following(
        &self,
        channel: ChannelId,
        root: MessageId,
        on: bool,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let (sh, look) = (self.shared.clone(), self.shared.clone());
        let shows = self.shows_at_once().then_some((channel, on));
        let change = (sh.following).change(root, shows, move || look.follows_changed());
        async move {
            let ask = async {
                sh.api.follow_thread(channel, root, on).await?;
                // The server says so to every device; this one needn't wait for it.
                let held = sh.cache.thread_follow(root)?;
                sh.thread_state(ThreadStateDto {
                    channel_id: channel,
                    root_id: root,
                    following: on,
                    read_seq: held.map_or(yapp_domain::Seq::ZERO, |f| f.read_seq),
                })
                .await
            };
            change.settle(ask).await
        }
    }

    /// You've read the thread under `root` up to its newest reply held here: at once on
    /// this device, and on the server (so on your others) when it keeps read marks: now,
    /// or if that fails (offline, say) on the next connection, if you follow the thread.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of #230: a fetch that fails anywhere (the list, or storing its roots)
    /// ends its recording, and the next one starts empty, so it reconciles normally.
    #[test]
    fn a_recording_ends_on_every_exit_and_the_next_starts_empty() {
        let meanwhile = Meanwhile::default();
        let (a, b, c) = (MessageId::new(), MessageId::new(), MessageId::new());
        {
            let _failed = meanwhile.start();
            meanwhile.note(a);
        } // an error returned with `?`
        meanwhile.note(b);
        let next = meanwhile.start();
        meanwhile.note(c);
        assert_eq!(next.finish(), [c].into_iter().collect());
        meanwhile.note(a);
        assert_eq!(meanwhile.start().finish(), HashSet::new());
    }
}
